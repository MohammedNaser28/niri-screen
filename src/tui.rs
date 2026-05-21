use std::collections::HashMap;
use std::io;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, List, ListItem, ListState, Paragraph,
};
use ratatui::Frame;

use crate::config::NiriConfig;
use crate::ipc;
use crate::types::{OutputInfo, OutputSettings, TRANSFORMS};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Focus {
    Outputs,
    Enable,
    Mode,
    Scale,
    X,
    Y,
    Transform,
    Apply,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum InputMode {
    None,
    EditingScale,
    EditingX,
    EditingY,
}

pub struct App {
    pub outputs: HashMap<String, OutputInfo>,
    pub output_names: Vec<String>,
    pub selected_idx: usize,

    pub settings: OutputSettings,
    pub dirty: bool,

    pub list_state: ListState,

    focus: Focus,
    input_mode: InputMode,
    edit_buffer: String,

    pub status_message: Option<String>,
    pub status_is_error: bool,
    quit: bool,
}

impl App {
    pub fn new() -> Result<Self> {
        let outputs = ipc::fetch_outputs()?;
        let output_names: Vec<String> = outputs.keys().cloned().collect();
        let info = outputs.get(&output_names[0]).unwrap();
        let settings = OutputSettings::from_output(info);

        let mut list_state = ListState::default();
        list_state.select(Some(0));

        Ok(Self {
            outputs,
            output_names,
            selected_idx: 0,
            settings,
            dirty: false,
            list_state,
            focus: Focus::Outputs,
            input_mode: InputMode::None,
            edit_buffer: String::new(),
            status_message: None,
            status_is_error: false,
            quit: false,
        })
    }

    pub fn select_output(&mut self, idx: usize) {
        self.selected_idx = idx;
        self.list_state.select(Some(idx));
        if let Some(name) = self.output_names.get(idx) {
            if let Some(info) = self.outputs.get(name) {
                self.settings = OutputSettings::from_output(info);
                self.dirty = false;
            }
        }
    }

    pub fn current_output_name(&self) -> &str {
        self.output_names
            .get(self.selected_idx)
            .map(|s| s.as_str())
            .unwrap_or("?")
    }

    pub fn current_output_info(&self) -> Option<&OutputInfo> {
        self.outputs.get(self.current_output_name())
    }

    pub fn save(&mut self) -> Result<()> {
        let name = self.current_output_name().to_string();
        let settings = self.settings.clone();

        let mode_string = if settings.enable {
            self.current_output_info()
                .and_then(|info| info.modes.get(settings.mode_index))
                .map(|m| m.mode_string())
        } else {
            None
        };

        let config = NiriConfig::new();
        config.apply_output(
            &name,
            mode_string.as_deref(),
            settings.scale,
            settings.x,
            settings.y,
            &settings.transform,
            settings.enable,
        )?;
        ipc::reload_config()?;
        self.dirty = false;
        Ok(())
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind != KeyEventKind::Press {
            return Ok(());
        }

        match self.input_mode {
            InputMode::EditingScale
            | InputMode::EditingX
            | InputMode::EditingY => {
                return self.handle_editing_key(key);
            }
            InputMode::None => {}
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                if self.input_mode != InputMode::None {
                    self.input_mode = InputMode::None;
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Outputs => Focus::Enable,
                    Focus::Enable => Focus::Mode,
                    Focus::Mode => Focus::Scale,
                    Focus::Scale => Focus::X,
                    Focus::X => Focus::Y,
                    Focus::Y => Focus::Transform,
                    Focus::Transform => Focus::Apply,
                    Focus::Apply => Focus::Outputs,
                };
            }
            KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Outputs => Focus::Apply,
                    Focus::Enable => Focus::Outputs,
                    Focus::Mode => Focus::Enable,
                    Focus::Scale => Focus::Mode,
                    Focus::X => Focus::Scale,
                    Focus::Y => Focus::X,
                    Focus::Transform => Focus::Y,
                    Focus::Apply => Focus::Transform,
                };
            }
            KeyCode::Up | KeyCode::Char('k') => match self.focus {
                Focus::Outputs => {
                    let idx = self.selected_idx.saturating_sub(1);
                    self.select_output(idx);
                }
                Focus::Mode => {
                    if self.settings.enable && self.settings.mode_index > 0 {
                        self.settings.mode_index -= 1;
                        self.dirty = true;
                    }
                }
                Focus::Transform => {
                    let idx = TRANSFORMS
                        .iter()
                        .position(|t| *t == self.settings.transform)
                        .unwrap_or(0);
                    if idx > 0 {
                        self.settings.transform = TRANSFORMS[idx - 1].to_string();
                        self.dirty = true;
                    }
                }
                Focus::Scale => {
                    self.settings.scale = (self.settings.scale * 10.0 - 1.0).max(0.5) / 10.0;
                    self.dirty = true;
                }
                Focus::X => {
                    self.settings.x -= 1;
                    self.dirty = true;
                }
                Focus::Y => {
                    self.settings.y -= 1;
                    self.dirty = true;
                }
                _ => {}
            },
            KeyCode::Down | KeyCode::Char('j') => match self.focus {
                Focus::Outputs => {
                    let idx = self
                        .selected_idx
                        .saturating_add(1)
                        .min(self.output_names.len().saturating_sub(1));
                    self.select_output(idx);
                }
                Focus::Mode => {
                    if self.settings.enable {
                        let max = self
                            .current_output_info()
                            .map(|i| i.modes.len().saturating_sub(1))
                            .unwrap_or(0);
                        if self.settings.mode_index < max {
                            self.settings.mode_index += 1;
                            self.dirty = true;
                        }
                    }
                }
                Focus::Transform => {
                    let idx = TRANSFORMS
                        .iter()
                        .position(|t| *t == self.settings.transform)
                        .unwrap_or(0);
                    if idx + 1 < TRANSFORMS.len() {
                        self.settings.transform = TRANSFORMS[idx + 1].to_string();
                        self.dirty = true;
                    }
                }
                Focus::Scale => {
                    self.settings.scale = (self.settings.scale * 10.0 + 1.0).min(5.0) / 10.0;
                    self.dirty = true;
                }
                Focus::X => {
                    self.settings.x += 1;
                    self.dirty = true;
                }
                Focus::Y => {
                    self.settings.y += 1;
                    self.dirty = true;
                }
                _ => {}
            },
            KeyCode::Enter => match self.focus {
                Focus::Enable => {
                    self.settings.enable = !self.settings.enable;
                    self.dirty = true;
                }
                Focus::Scale => {
                    self.edit_buffer = format!("{:.2}", self.settings.scale);
                    self.input_mode = InputMode::EditingScale;
                }
                Focus::X => {
                    self.edit_buffer = self.settings.x.to_string();
                    self.input_mode = InputMode::EditingX;
                }
                Focus::Y => {
                    self.edit_buffer = self.settings.y.to_string();
                    self.input_mode = InputMode::EditingY;
                }
                Focus::Apply => {
                    match self.save() {
                        Ok(()) => {
                            self.status_message =
                                Some("Settings saved and applied".to_string());
                            self.status_is_error = false;
                        }
                        Err(e) => {
                            self.status_message =
                                Some(format!("Error: {e}"));
                            self.status_is_error = true;
                        }
                    }
                }
                _ => {}
            },
            KeyCode::Char('s')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                match self.save() {
                    Ok(()) => {
                        self.status_message =
                            Some("Settings saved and applied".to_string());
                        self.status_is_error = false;
                    }
                    Err(e) => {
                        self.status_message =
                            Some(format!("Error: {e}"));
                        self.status_is_error = true;
                    }
                }
            }
            _ => {}
        }

        Ok(())
    }

    fn handle_editing_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Enter => {
                let val: String = self.edit_buffer.drain(..).collect();
                match self.input_mode {
                    InputMode::EditingScale => {
                        if let Ok(v) = val.parse::<f64>() {
                            self.settings.scale = v.max(0.25).min(5.0);
                            self.dirty = true;
                        }
                    }
                    InputMode::EditingX => {
                        if let Ok(v) = val.parse::<i32>() {
                            self.settings.x = v;
                            self.dirty = true;
                        }
                    }
                    InputMode::EditingY => {
                        if let Ok(v) = val.parse::<i32>() {
                            self.settings.y = v;
                            self.dirty = true;
                        }
                    }
                    _ => {}
                }
                self.input_mode = InputMode::None;
            }
            KeyCode::Esc => {
                self.edit_buffer.clear();
                self.input_mode = InputMode::None;
            }
            KeyCode::Backspace => {
                self.edit_buffer.pop();
            }
            KeyCode::Char(c) => {
                if c.is_ascii_digit()
                    || c == '.'
                    || c == '-'
                    || c == '+'
                {
                    self.edit_buffer.push(c);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn run(&mut self) -> Result<()> {
        use crossterm::execute;
        use crossterm::terminal::{
            disable_raw_mode, enable_raw_mode, EnterAlternateScreen,
            LeaveAlternateScreen,
        };

        let mut stdout = io::stdout();
        enable_raw_mode()?;
        execute!(stdout, EnterAlternateScreen)?;

        let mut terminal = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(stdout))?;

        let res = self.run_loop(&mut terminal);

        disable_raw_mode()?;
        execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
        terminal.show_cursor()?;

        res
    }

    fn run_loop(&mut self, terminal: &mut ratatui::Terminal<impl ratatui::backend::Backend>) -> Result<()> {
        while !self.quit {
            terminal.draw(|f| self.draw(f))?;

            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(key) => self.handle_key(key)?,
                    Event::Resize(_, _) => {}
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(area);

        self.draw_header(f, chunks[0]);
        self.draw_body(f, chunks[1]);
        self.draw_footer(f, chunks[2]);
    }

    fn draw_header(&self, f: &mut Frame, area: Rect) {
        let title = Line::from(vec![
            Span::styled(
                " niri Display Manager ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                "[Ctrl+S] Save & Apply",
                Style::default().fg(Color::DarkGray),
            ),
        ]);
        f.render_widget(Paragraph::new(title), area);
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect) {
        let help = Line::from(vec![
            Span::raw(" Tab/Shift+Tab:Focus  "),
            Span::raw("↑↓:Change  "),
            Span::raw("Enter:Toggle/Edit  "),
            Span::raw("Esc:Quit  "),
            Span::raw("Ctrl+S:Save"),
        ]);
        f.render_widget(
            Paragraph::new(help)
                .style(Style::default().fg(Color::DarkGray)),
            area,
        );
    }

    fn draw_body(&mut self, f: &mut Frame, area: Rect) {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(30), Constraint::Min(0)])
            .split(area);

        self.draw_outputs_panel(f, chunks[0]);
        self.draw_settings_panel(f, chunks[1]);
    }

    fn draw_outputs_panel(&self, f: &mut Frame, area: Rect) {
        let items: Vec<ListItem> = self
            .output_names
            .iter()
            .map(|name| {
                let info = self.outputs.get(name).unwrap();
                let active = info.logical.width > 0;
                let label = if active {
                    format!(" ● {name}")
                } else {
                    format!(" ○ {name}")
                };
                ListItem::new(label)
            })
            .collect();

        let border_style = if self.focus == Focus::Outputs {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        };

        let block = Block::default()
            .title(" Displays ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(border_style);

        let mut state = self.list_state.clone();
        let list = List::new(items)
            .block(block)
            .highlight_style(
                Style::default()
                    .bg(Color::Cyan)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("> ");

        f.render_stateful_widget(list, area, &mut state);
    }

    fn draw_settings_panel(&self, f: &mut Frame, area: Rect) {
        let block = Block::default()
            .title(format!(" Output: {}", self.current_output_name()))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded);

        let inner = block.inner(area);
        f.render_widget(block, area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(3),
                Constraint::Min(0),
            ])
            .split(inner);

        let mut y = 0;

        let highlight = |fld: Focus| -> Style {
            if self.focus == fld {
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            }
        };

        // Enable
        let enable_val = if self.settings.enable { "✓ Yes" } else { "✗ No" };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" Enabled: ", highlight(Focus::Enable)),
                Span::raw(enable_val),
            ]))
            .style(highlight(Focus::Enable)),
            chunks[y],
        );
        y += 1;

        // Mode
        let mode_label = self
            .current_output_info()
            .and_then(|i| i.modes.get(self.settings.mode_index))
            .map(|m| m.label())
            .unwrap_or_else(|| "N/A".to_string());
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" Mode:     ", highlight(Focus::Mode)),
                Span::raw(mode_label),
            ]))
            .style(highlight(Focus::Mode)),
            chunks[y],
        );
        y += 1;

        // Scale
        let scale_text = match self.input_mode {
            InputMode::EditingScale => format!("{}_", self.edit_buffer),
            _ => format!("{:.2}", self.settings.scale),
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" Scale:    ", highlight(Focus::Scale)),
                Span::raw(scale_text),
            ]))
            .style(highlight(Focus::Scale)),
            chunks[y],
        );
        y += 1;

        // Position X
        let x_text = match self.input_mode {
            InputMode::EditingX => format!("{}_", self.edit_buffer),
            _ => self.settings.x.to_string(),
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" Pos X:    ", highlight(Focus::X)),
                Span::raw(x_text),
            ]))
            .style(highlight(Focus::X)),
            chunks[y],
        );
        y += 1;

        // Position Y
        let y_text = match self.input_mode {
            InputMode::EditingY => format!("{}_", self.edit_buffer),
            _ => self.settings.y.to_string(),
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" Pos Y:    ", highlight(Focus::Y)),
                Span::raw(y_text),
            ]))
            .style(highlight(Focus::Y)),
            chunks[y],
        );
        y += 1;

        // Transform
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" Transform:", highlight(Focus::Transform)),
                Span::raw(format!(" {}", self.settings.transform)),
            ]))
            .style(highlight(Focus::Transform)),
            chunks[y],
        );
        y += 1;

        // Apply button
        let apply_bg = if self.focus == Focus::Apply {
            Color::Cyan
        } else if self.dirty {
            Color::Yellow
        } else {
            Color::DarkGray
        };
        let apply_fg = if self.focus == Focus::Apply || self.dirty {
            Color::Black
        } else {
            Color::Black
        };
        let apply_border = if self.focus == Focus::Apply {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        f.render_widget(
            Paragraph::new("  [ Apply ]  ")
                .block(Block::default().borders(Borders::ALL).border_style(apply_border))
                .style(Style::default().bg(apply_bg).fg(apply_fg).add_modifier(Modifier::BOLD)),
            chunks[y],
        );
        y += 1;

        // Status message
        if let Some(msg) = &self.status_message {
            let color = if self.status_is_error { Color::Red } else { Color::Green };
            f.render_widget(
                Paragraph::new(msg.as_str()).style(Style::default().fg(color)),
                chunks[y],
            );
        }
    }
}
