mod canvas;
mod focus;
mod help;
mod input;
mod layout;
mod outputs;
mod settings;
mod theme;

use std::io;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::core::{ApplyMode, Core, StatusKind};
use crate::domain::pending_changes;

use focus::Focus;
use layout::{classify, split_body};
use theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq)]
enum InputMode {
    None,
    EditingScale,
    EditingX,
    EditingY,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Overlay {
    None,
    Help,
    QuitConfirm,
}

struct DragState {
    output_name: String,
    orig_x: i32,
    orig_y: i32,
    mouse_col: u16,
    mouse_row: u16,
    origin_x: f64,
    origin_y: f64,
    scale: f64,
}

#[derive(Default)]
struct Hits {
    outputs: Rect,
    layout: Rect,
    layout_inner: Rect,
    apply: [Rect; 3],
    fields: Vec<(Focus, Rect)>,
    list_rows: Vec<(usize, Rect)>,
}

pub struct App {
    core: Core,
    focus: Focus,
    input_mode: InputMode,
    overlay: Overlay,
    edit_buffer: String,
    drag_state: Option<DragState>,
    hits: Hits,
    theme: Theme,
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
        Ok(Self {
            core,
            focus: Focus::Outputs,
            input_mode: InputMode::None,
            overlay: Overlay::None,
            edit_buffer: String::new(),
            drag_state: None,
            hits: Hits::default(),
            theme: Theme::default_theme(),
            quit: false,
        })
    }

    fn current_output_name(&self) -> &str {
        self.core.selected_name().unwrap_or("?")
    }

    fn selected_idx(&self) -> usize {
        self.core.selected_index().unwrap_or(0)
    }

    fn select_output(&mut self, idx: usize) {
        self.core.select_index(idx);
    }

    fn apply(&mut self, mode: ApplyMode) {
        match self.core.apply_selected(mode) {
            Ok(()) => {
                let msg = match mode {
                    ApplyMode::Live => format!(
                        "{} updated live (not written to config)",
                        self.current_output_name()
                    ),
                    ApplyMode::Persistent => {
                        format!(
                            "Configuration saved and reloaded ({})",
                            self.current_output_name()
                        )
                    }
                    ApplyMode::LiveAndPersistent => {
                        format!(
                            "{} applied live and saved to config",
                            self.current_output_name()
                        )
                    }
                };
                self.core.set_status_kind(msg, StatusKind::Success);
            }
            Err(e) => {
                let msg = format!("{e:#}");
                let kind = if msg.contains("Applied:")
                    || msg.contains("runtime was updated")
                    || msg.contains("configuration written")
                {
                    StatusKind::Warning
                } else {
                    StatusKind::Error
                };
                self.core.set_status_kind(format!("Failed:\n{msg}"), kind);
            }
        }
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
        if area.width < 20 || area.height < 6 {
            f.render_widget(Paragraph::new("Terminal too small (need ~20x6)"), area);
            return;
        }
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(3),
                Constraint::Length(1),
            ])
            .split(area);
        self.draw_header(f, chunks[0]);
        self.draw_body(f, chunks[1]);
        self.draw_footer(f, chunks[2]);
        match self.overlay {
            Overlay::Help => help::draw_help(f, area, &self.theme),
            Overlay::QuitConfirm => help::draw_quit(f, area, &self.theme),
            Overlay::None => {}
        }
    }

    fn draw_header(&self, f: &mut Frame, area: Rect) {
        let ver = env!("CARGO_PKG_VERSION");
        let dirty = if self.core.is_dirty() {
            let n = self
                .core
                .selected()
                .and_then(|o| self.core.draft().map(|d| pending_changes(o, d).len()))
                .unwrap_or(0);
            format!("  {n} pending")
        } else {
            String::new()
        };
        let title = Line::from(vec![
            Span::styled(" niri Display Manager ", self.theme.header),
            Span::styled(format!("  v{ver}"), self.theme.muted),
            Span::styled(dirty, self.theme.dirty),
        ]);
        f.render_widget(Paragraph::new(title), area);
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect) {
        let help = Line::from(vec![
            Span::raw(" Tab field  "),
            Span::raw("Arrows edit  "),
            Span::raw("L/S/B apply  "),
            Span::raw("r refresh  "),
            Span::raw("? help  "),
            Span::raw("q quit"),
        ]);
        f.render_widget(Paragraph::new(help).style(self.theme.muted), area);
    }

    fn draw_body(&mut self, f: &mut Frame, area: Rect) {
        let kind = classify(area);
        let panes = split_body(area, kind);
        self.hits.outputs = panes.outputs;
        self.hits.layout = panes.layout;
        self.hits.layout_inner = if panes.layout.width > 2 && panes.layout.height > 2 {
            Rect {
                x: panes.layout.x.saturating_add(1),
                y: panes.layout.y.saturating_add(1),
                width: panes.layout.width.saturating_sub(2),
                height: panes.layout.height.saturating_sub(2),
            }
        } else {
            Rect::new(0, 0, 0, 0)
        };
        let theme = self.theme;
        self.draw_outputs(f, panes.outputs, &theme);
        if panes.layout.width >= 4 && panes.layout.height >= 3 {
            self.draw_canvas(f, panes.layout, &theme);
        }
        self.draw_settings(f, panes.settings, &theme);
    }
}
