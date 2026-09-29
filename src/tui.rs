use std::io;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph};
use ratatui::Frame;

use crate::core::{ApplyMode, Core};
use crate::domain::{preview_rect, Output, OutputSettings, Position, Transform};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Focus {
    Outputs,
    Layout,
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

struct DragState {
    output_name: String,
    orig_x: i32,
    orig_y: i32,
    mouse_col: u16,
    mouse_row: u16,
    bb_min_x: i32,
    bb_min_y: i32,
    scale: f64,
}

pub struct App {
    core: Core,
    list_state: ListState,
    focus: Focus,
    input_mode: InputMode,
    edit_buffer: String,
    drag_state: Option<DragState>,
    layout_area: Rect,
    quit: bool,
}

impl App {
    pub fn new(mut core: Core) -> Result<Self> {
        if core.outputs().is_empty() {
            anyhow::bail!("niri reported no outputs");
        }
        if core.selected().is_none() {
            core.select_index(0);
        }
        let mut list_state = ListState::default();
        list_state.select(core.selected_index());

        Ok(Self {
            core,
            list_state,
            focus: Focus::Outputs,
            input_mode: InputMode::None,
            edit_buffer: String::new(),
            drag_state: None,
            layout_area: Rect::new(0, 0, 0, 0),
            quit: false,
        })
    }

    fn current_output_name(&self) -> &str {
        self.core.selected_name().unwrap_or("?")
    }

    fn selected_idx(&self) -> usize {
        self.core.selected_index().unwrap_or(0)
    }

    fn current_output(&self) -> Option<&Output> {
        self.core.selected()
    }

    fn settings(&self) -> Option<&OutputSettings> {
        self.core.draft()
    }

    pub fn select_output(&mut self, idx: usize) {
        self.core.select_index(idx);
        self.list_state.select(self.core.selected_index());
    }

    fn layout_rects(&self) -> Vec<(String, i32, i32, i32, i32)> {
        let selected = self.core.selected_name().map(str::to_string);
        self.core
            .outputs()
            .iter()
            .filter_map(|output| {
                let draft = if selected.as_deref() == Some(output.name.as_str()) {
                    self.core.draft()
                } else {
                    None
                };
                let (Position { x, y }, size) = preview_rect(output, draft)?;
                Some((
                    output.name.as_str().to_string(),
                    x,
                    y,
                    size.width as i32,
                    size.height as i32,
                ))
            })
            .collect()
    }

    pub fn save(&mut self) -> Result<()> {
        self.core.apply_selected(ApplyMode::Persistent)?;
        Ok(())
    }

    fn apply(&mut self, mode: ApplyMode) {
        match self.core.apply_selected(mode) {
            Ok(()) => {
                let msg = match mode {
                    ApplyMode::Live => "Applied live (not saved to config)",
                    ApplyMode::Persistent => "Saved to config and reloaded",
                    ApplyMode::LiveAndPersistent => "Applied live and saved to config",
                };
                self.core.set_status(msg, false);
            }
            Err(e) => {
                self.core.set_status(format!("Error: {e:#}"), true);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind != KeyEventKind::Press {
            return Ok(());
        }

        match self.input_mode {
            InputMode::EditingScale | InputMode::EditingX | InputMode::EditingY => {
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
                    Focus::Outputs => Focus::Layout,
                    Focus::Layout => Focus::Enable,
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
                    Focus::Layout => Focus::Outputs,
                    Focus::Enable => Focus::Layout,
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
                    let idx = self.selected_idx().saturating_sub(1);
                    self.select_output(idx);
                }
                Focus::Layout => {
                    if let Some(d) = self.core.draft_mut() {
                        d.position.y -= 1;
                        self.core.mark_dirty();
                    }
                }
                Focus::Mode => {
                    if let (Some(output), Some(draft)) = (self.core.selected(), self.core.draft()) {
                        if draft.enabled {
                            let idx = draft.mode_index(output);
                            if idx > 0 {
                                let mode = output.modes.get(idx - 1).copied();
                                if let Some(d) = self.core.draft_mut() {
                                    d.mode = mode;
                                    self.core.mark_dirty();
                                }
                            }
                        }
                    }
                }
                Focus::Transform => {
                    let current = self.settings().map(|s| s.transform);
                    if let Some(t) = current {
                        let idx = Transform::ALL.iter().position(|x| *x == t).unwrap_or(0);
                        if idx > 0 {
                            if let Some(d) = self.core.draft_mut() {
                                d.transform = Transform::ALL[idx - 1];
                                self.core.mark_dirty();
                            }
                        }
                    }
                }
                Focus::Scale => {
                    if let Some(d) = self.core.draft_mut() {
                        d.scale.0 = (d.scale.0 * 10.0 - 1.0).max(0.5) / 10.0;
                        self.core.mark_dirty();
                    }
                }
                Focus::X => {
                    if let Some(d) = self.core.draft_mut() {
                        d.position.x -= 1;
                        self.core.mark_dirty();
                    }
                }
                Focus::Y => {
                    if let Some(d) = self.core.draft_mut() {
                        d.position.y -= 1;
                        self.core.mark_dirty();
                    }
                }
                _ => {}
            },
            KeyCode::Down | KeyCode::Char('j') => match self.focus {
                Focus::Outputs => {
                    let max = self.core.outputs().len().saturating_sub(1);
                    let idx = self.selected_idx().saturating_add(1).min(max);
                    self.select_output(idx);
                }
                Focus::Layout => {
                    if let Some(d) = self.core.draft_mut() {
                        d.position.y += 1;
                        self.core.mark_dirty();
                    }
                }
                Focus::Mode => {
                    if let (Some(output), Some(draft)) = (self.core.selected(), self.core.draft()) {
                        if draft.enabled {
                            let idx = draft.mode_index(output);
                            let max = output.modes.len().saturating_sub(1);
                            if idx < max {
                                let mode = output.modes.get(idx + 1).copied();
                                if let Some(d) = self.core.draft_mut() {
                                    d.mode = mode;
                                    self.core.mark_dirty();
                                }
                            }
                        }
                    }
                }
                Focus::Transform => {
                    let current = self.settings().map(|s| s.transform);
                    if let Some(t) = current {
                        let idx = Transform::ALL.iter().position(|x| *x == t).unwrap_or(0);
                        if idx + 1 < Transform::ALL.len() {
                            if let Some(d) = self.core.draft_mut() {
                                d.transform = Transform::ALL[idx + 1];
                                self.core.mark_dirty();
                            }
                        }
                    }
                }
                Focus::Scale => {
                    if let Some(d) = self.core.draft_mut() {
                        d.scale.0 = (d.scale.0 * 10.0 + 1.0).min(5.0) / 10.0;
                        self.core.mark_dirty();
                    }
                }
                Focus::X => {
                    if let Some(d) = self.core.draft_mut() {
                        d.position.x += 1;
                        self.core.mark_dirty();
                    }
                }
                Focus::Y => {
                    if let Some(d) = self.core.draft_mut() {
                        d.position.y += 1;
                        self.core.mark_dirty();
                    }
                }
                _ => {}
            },
            KeyCode::Left | KeyCode::Char('h') if self.focus == Focus::Layout => {
                if let Some(d) = self.core.draft_mut() {
                    d.position.x -= 1;
                    self.core.mark_dirty();
                }
            }
            KeyCode::Right | KeyCode::Char('l') if self.focus == Focus::Layout => {
                if let Some(d) = self.core.draft_mut() {
                    d.position.x += 1;
                    self.core.mark_dirty();
                }
            }
            KeyCode::Enter => match self.focus {
                Focus::Enable => {
                    if let Some(d) = self.core.draft_mut() {
                        d.enabled = !d.enabled;
                        self.core.mark_dirty();
                    }
                }
                Focus::Scale => {
                    if let Some(s) = self.settings() {
                        self.edit_buffer = format!("{:.2}", s.scale.0);
                        self.input_mode = InputMode::EditingScale;
                    }
                }
                Focus::X => {
                    if let Some(s) = self.settings() {
                        self.edit_buffer = s.position.x.to_string();
                        self.input_mode = InputMode::EditingX;
                    }
                }
                Focus::Y => {
                    if let Some(s) = self.settings() {
                        self.edit_buffer = s.position.y.to_string();
                        self.input_mode = InputMode::EditingY;
                    }
                }
                Focus::Apply => self.apply(ApplyMode::Live),
                _ => {}
            },
            KeyCode::Char('l') | KeyCode::Char('L') if self.focus == Focus::Apply => {
                self.apply(ApplyMode::Live);
            }
            KeyCode::Char('b') | KeyCode::Char('B') if self.focus == Focus::Apply => {
                self.apply(ApplyMode::LiveAndPersistent);
            }
            KeyCode::Char('s') | KeyCode::Char('S')
                if self.focus == Focus::Apply && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.apply(ApplyMode::Persistent);
            }
            KeyCode::Char('s') | KeyCode::Char('S')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.apply(ApplyMode::LiveAndPersistent);
            }
            KeyCode::Char('s') | KeyCode::Char('S')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.apply(ApplyMode::Persistent);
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
                            if let Some(d) = self.core.draft_mut() {
                                d.scale.0 = v.clamp(0.25, 5.0);
                                self.core.mark_dirty();
                            }
                        }
                    }
                    InputMode::EditingX => {
                        if let Ok(v) = val.parse::<i32>() {
                            if let Some(d) = self.core.draft_mut() {
                                d.position.x = v;
                                self.core.mark_dirty();
                            }
                        }
                    }
                    InputMode::EditingY => {
                        if let Ok(v) = val.parse::<i32>() {
                            if let Some(d) = self.core.draft_mut() {
                                d.position.y = v;
                                self.core.mark_dirty();
                            }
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
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' => {
                self.edit_buffer.push(c);
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Result<()> {
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let col = event.column;
                let row = event.row;
                let la = self.layout_area;

                if col < la.left() || col >= la.right() || row < la.top() || row >= la.bottom() {
                    return Ok(());
                }

                let inner = Rect {
                    x: la.x + 1,
                    y: la.y + 1,
                    width: la.width.saturating_sub(2),
                    height: la.height.saturating_sub(2),
                };
                if inner.width < 8 || inner.height < 4 {
                    return Ok(());
                }

                let rects = self.layout_rects();

                if rects.is_empty() {
                    return Ok(());
                }

                let min_x = rects.iter().map(|r| r.1).min().unwrap_or(0);
                let min_y = rects.iter().map(|r| r.2).min().unwrap_or(0);
                let max_r = rects.iter().map(|r| r.1 + r.3).max().unwrap_or(1);
                let max_b = rects.iter().map(|r| r.2 + r.4).max().unwrap_or(1);
                let virt_w = (max_r - min_x).max(1) as f64;
                let virt_h = (max_b - min_y).max(1) as f64;
                let scale = ((inner.width as f64) / virt_w)
                    .min((inner.height as f64) / virt_h)
                    .min(1.0);
                let ox = inner.x as f64;
                let oy = inner.y as f64;

                let mut clicked: Option<usize> = None;
                for (i, &(_, x, y, w, h)) in rects.iter().enumerate() {
                    let sx = ox + (x as f64 - min_x as f64) * scale;
                    let sy = oy + (y as f64 - min_y as f64) * scale;
                    let sw = (w as f64 * scale).max(3.0);
                    let sh = (h as f64 * scale).max(2.0);
                    let mx = col as f64;
                    let my = row as f64;
                    if mx >= sx && mx < sx + sw && my >= sy && my < sy + sh {
                        clicked = Some(i);
                        break;
                    }
                }

                if let Some(idx) = clicked {
                    let name = rects[idx].0.clone();

                    if let Some(pi) = self
                        .core
                        .outputs()
                        .iter()
                        .position(|o| o.name.as_str() == name)
                    {
                        if pi != self.selected_idx() {
                            self.select_output(pi);
                            self.focus = Focus::Layout;
                        }
                    }

                    let settings = if name == self.current_output_name() {
                        self.settings()
                            .map(|s| (s.position.x, s.position.y))
                            .unwrap_or((0, 0))
                    } else if let Some(output) = self.core.get(&name) {
                        (output.position.x, output.position.y)
                    } else {
                        return Ok(());
                    };

                    self.drag_state = Some(DragState {
                        output_name: name,
                        orig_x: settings.0,
                        orig_y: settings.1,
                        mouse_col: col,
                        mouse_row: row,
                        bb_min_x: min_x,
                        bb_min_y: min_y,
                        scale,
                    });
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let drag = match self.drag_state.take() {
                    Some(d) => d,
                    None => return Ok(()),
                };

                let cur_name = self.current_output_name().to_string();
                if drag.output_name != cur_name {
                    self.drag_state = None;
                    return Ok(());
                }

                let dc = (event.column as f64 - drag.mouse_col as f64) / drag.scale;
                let dr = (event.row as f64 - drag.mouse_row as f64) / drag.scale;

                if let Some(d) = self.core.draft_mut() {
                    d.position.x = drag.orig_x + dc.round() as i32;
                    d.position.y = drag.orig_y + dr.round() as i32;
                    self.core.mark_dirty();
                }

                self.drag_state = Some(drag);
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.drag_state = None;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn run(&mut self) -> Result<()> {
        use crossterm::execute;
        use crossterm::terminal::{
            disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
        };

        let mut stdout = io::stdout();
        enable_raw_mode()?;
        execute!(stdout, EnterAlternateScreen)?;
        execute!(stdout, crossterm::event::EnableMouseCapture)?;

        let mut terminal = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(stdout))?;

        let res = self.run_loop(&mut terminal);

        execute!(
            terminal.backend_mut(),
            crossterm::event::DisableMouseCapture
        )?;
        disable_raw_mode()?;
        execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
        terminal.show_cursor()?;

        res
    }

    fn run_loop(
        &mut self,
        terminal: &mut ratatui::Terminal<impl ratatui::backend::Backend>,
    ) -> Result<()> {
        while !self.quit {
            terminal.draw(|f| self.draw(f))?;

            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(key) => self.handle_key(key)?,
                    Event::Mouse(mouse) => self.handle_mouse(mouse)?,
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
                " [Drag layout to position]",
                Style::default().fg(Color::DarkGray),
            ),
            Span::raw("  "),
            Span::styled(
                " [Enter] Live  [Ctrl+S] Save  [Ctrl+Shift+S] Both",
                Style::default().fg(Color::DarkGray),
            ),
        ]);
        f.render_widget(Paragraph::new(title), area);
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect) {
        let help = Line::from(vec![
            Span::raw(" Tab:Focus  "),
            Span::raw("↑↓←→:Move  "),
            Span::raw("Drag:Position  "),
            Span::raw("Enter:Edit/Live  "),
            Span::raw("Esc:Quit  "),
            Span::raw("^S:Save  "),
            Span::raw("^S+Shift:Both"),
        ]);
        f.render_widget(
            Paragraph::new(help).style(Style::default().fg(Color::DarkGray)),
            area,
        );
    }

    fn draw_body(&mut self, f: &mut Frame, area: Rect) {
        let vert = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(area);

        self.layout_area = vert[0];
        self.draw_layout_panel(f, vert[0]);

        let horiz = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(20), Constraint::Min(0)])
            .split(vert[1]);

        self.draw_outputs_panel(f, horiz[0]);
        self.draw_settings_panel(f, horiz[1]);
    }

    fn draw_outputs_panel(&self, f: &mut Frame, area: Rect) {
        let items: Vec<ListItem> = self
            .core
            .outputs()
            .iter()
            .map(|output| {
                let name = output.name.as_str();
                let label = if output.enabled {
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

    fn draw_layout_panel(&self, f: &mut Frame, area: Rect) {
        let border_style = if self.focus == Focus::Layout {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        };

        let block = Block::default()
            .title(" Layout ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(border_style);

        let inner = block.inner(area);
        f.render_widget(block, area);

        if inner.width < 8 || inner.height < 4 {
            return;
        }

        let rects = self.layout_rects();

        if rects.is_empty() {
            f.render_widget(
                Paragraph::new("No enabled outputs").style(Style::default().fg(Color::DarkGray)),
                inner,
            );
            return;
        }

        let (min_x, min_y, scale) = if let Some(ref drag) = self.drag_state {
            (drag.bb_min_x, drag.bb_min_y, drag.scale)
        } else {
            let mnx = rects.iter().map(|r| r.1).min().unwrap_or(0);
            let mny = rects.iter().map(|r| r.2).min().unwrap_or(0);
            let max_r = rects.iter().map(|r| r.1 + r.3).max().unwrap_or(1);
            let max_b = rects.iter().map(|r| r.2 + r.4).max().unwrap_or(1);
            let vw = (max_r - mnx).max(1) as f64;
            let vh = (max_b - mny).max(1) as f64;
            let s = (inner.width as f64 / vw)
                .min(inner.height as f64 / vh)
                .min(1.0);
            (mnx, mny, s)
        };

        let ox = inner.left() as f64;
        let oy = inner.top() as f64;

        let buf = f.buffer_mut();
        for (name, x, y, w, h) in &rects {
            let x = *x;
            let y = *y;
            let w = *w;
            let h = *h;
            let sx = ox + (x as f64 - min_x as f64) * scale;
            let sy = oy + (y as f64 - min_y as f64) * scale;
            let sw = (w as f64 * scale).max(3.0);
            let sh = (h as f64 * scale).max(2.0);

            let selected = name.as_str() == self.current_output_name();
            let fg = if selected { Color::Cyan } else { Color::White };
            let bg = if selected {
                Color::DarkGray
            } else {
                Color::Reset
            };

            let x1 = sx as u16;
            let y1 = sy as u16;
            let x2 = (sx + sw - 1.0) as u16;
            let y2 = (sy + sh - 1.0) as u16;

            // horizontal borders
            for cx in x1..=x2.min(area.right().saturating_sub(1)) {
                if cx < area.right() && y1 < area.bottom() {
                    let c = &mut buf[(cx, y1)];
                    c.set_char('─');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
                if y2 < area.bottom() {
                    let c = &mut buf[(cx, y2)];
                    c.set_char('─');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
            }
            // vertical borders
            for cy in y1..=y2.min(area.bottom().saturating_sub(1)) {
                if x1 < area.right() && cy < area.bottom() {
                    let c = &mut buf[(x1, cy)];
                    c.set_char('│');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
                if x2 < area.right() && cy < area.bottom() {
                    let c = &mut buf[(x2, cy)];
                    c.set_char('│');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
            }
            // corners
            let corners = [(x1, y1, '┌'), (x2, y1, '┐'), (x1, y2, '└'), (x2, y2, '┘')];
            for &(cx, cy, ch) in &corners {
                if cx < area.right() && cy < area.bottom() {
                    let c = &mut buf[(cx, cy)];
                    c.set_char(ch);
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
            }

            // fill interior with bg for selected
            if selected {
                for cy in (y1 + 1)..y2 {
                    for cx in (x1 + 1)..x2 {
                        if cx < area.right() && cy < area.bottom() {
                            let c = &mut buf[(cx, cy)];
                            c.set_char(' ');
                            c.set_fg(fg);
                            c.set_bg(bg);
                        }
                    }
                }
            }

            // label
            let label = name;
            let label_x = x1 + 1;
            let label_y = if sw > 5.0 { y1 + 1 } else { y1 };
            buf.set_stringn(
                label_x,
                label_y,
                label,
                (sw as u16).saturating_sub(2) as usize,
                Style::default().fg(fg).bg(bg),
            );
        }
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
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            }
        };

        let settings = match self.settings() {
            Some(s) => s,
            None => return,
        };

        // Enable
        let enable_val = if settings.enabled {
            "✓ Yes"
        } else {
            "✗ No"
        };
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
        let mode_label = settings
            .mode
            .or_else(|| self.current_output().and_then(|o| o.current))
            .map(|m| m.display_label())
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
            _ => format!("{:.2}", settings.scale.0),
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
            _ => settings.position.x.to_string(),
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
            _ => settings.position.y.to_string(),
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
                Span::raw(format!(" {}", settings.transform)),
            ]))
            .style(highlight(Focus::Transform)),
            chunks[y],
        );
        y += 1;

        // Apply button
        let apply_bg = if self.focus == Focus::Apply {
            Color::Cyan
        } else if self.core.is_dirty() {
            Color::Yellow
        } else {
            Color::DarkGray
        };
        let apply_fg = Color::Black;
        let apply_border = if self.focus == Focus::Apply {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        f.render_widget(
            Paragraph::new(" [L]ive [S]ave [B]oth ")
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(apply_border),
                )
                .style(
                    Style::default()
                        .bg(apply_bg)
                        .fg(apply_fg)
                        .add_modifier(Modifier::BOLD),
                ),
            chunks[y],
        );
        y += 1;

        // Status message
        if let Some((msg, is_error)) = self.core.status() {
            let color = if is_error { Color::Red } else { Color::Green };
            f.render_widget(
                Paragraph::new(msg).style(Style::default().fg(color)),
                chunks[y],
            );
        }
    }
}
