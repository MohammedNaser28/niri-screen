mod canvas;
mod focus;
mod help;
mod input;
mod interact;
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

use crate::core::{ApplyMode, ApplyPendingReport, Core, StatusKind};

use focus::Focus;
use interact::Interaction;
use layout::{classify, split_body, Fit};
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
    interaction: Interaction,
    hovered: Option<String>,
    hits: Hits,
    theme: Theme,
    viewport: Option<Fit>,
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
            interaction: Interaction::Idle,
            hovered: None,
            hits: Hits::default(),
            theme: Theme::default_theme(),
            viewport: None,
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
        if self.interaction.is_moving() {
            return;
        }
        let already = self
            .core
            .outputs()
            .get(idx)
            .is_some_and(|o| self.core.selected_name() == Some(o.name.as_str()));
        if already {
            return;
        }
        self.core.select_index(idx);
    }

    fn apply(&mut self, mode: ApplyMode) {
        let report = match self.core.apply_pending(mode) {
            Ok(report) => report,
            Err(e) => {
                self.core
                    .set_status_kind(format!("Failed:\n{e:#}"), StatusKind::Error);
                return;
            }
        };
        if report.is_empty() {
            self.core
                .set_status_kind("No changes to apply.", StatusKind::Info);
            return;
        }
        let (msg, kind) = format_apply_report(&report, mode);
        self.core.set_status_kind(msg, kind);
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
            let n = self.core.pending_change_count();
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
        let help = if let Some(m) = self.interaction.moving() {
            let pos = self
                .core
                .draft()
                .map(|d| format!("{}, {}", d.position.x, d.position.y))
                .unwrap_or_else(|| "-".into());
            Line::from(vec![
                Span::styled(
                    format!(" Moving {}  Position {}  ", m.output_name, pos),
                    self.theme.warning,
                ),
                Span::raw("Enter finish  Esc cancel  Shift 10px  Ctrl 100px"),
            ])
        } else {
            // Always name the keyboard-focus target: color alone is not
            // enough to know where keypresses will go (arrows move the
            // monitor on Layout/Position, but adjust the focused setting
            // everywhere else).
            let focus_text = match self.input_mode {
                InputMode::None => format!("  Focus: {}", self.focus.name()),
                InputMode::EditingScale => "  Editing scale (Enter confirm, Esc cancel)".into(),
                InputMode::EditingX | InputMode::EditingY => {
                    "  Editing position (Enter confirm, Esc cancel)".into()
                }
            };
            Line::from(vec![
                Span::raw(" Tab field  "),
                Span::raw("m move  "),
                Span::raw("f fit  "),
                Span::raw("Drag  "),
                Span::raw("L/S/B apply  "),
                Span::raw("? help  "),
                Span::raw("q quit"),
                Span::styled(focus_text, self.theme.accent),
            ])
        };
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
        self.ensure_viewport();
        let theme = self.theme;
        self.draw_outputs(f, panes.outputs, &theme);
        if panes.layout.width >= 4 && panes.layout.height >= 3 {
            self.draw_canvas(f, panes.layout, &theme);
        }
        self.draw_settings(f, panes.settings, &theme);
    }
}

/// Human-readable summary of what [`Core::apply_pending`] actually did.
///
/// Success messages name the applied outputs; partial failures name the
/// failed outputs with their reasons instead of claiming success.
fn format_apply_report(report: &ApplyPendingReport, mode: ApplyMode) -> (String, StatusKind) {
    if report.is_empty() {
        return ("No changes to apply.".to_string(), StatusKind::Info);
    }
    if report.failed.is_empty() {
        let n = report.applied_change_count();
        let change_word = if n == 1 { "change" } else { "changes" };
        let header = match mode {
            ApplyMode::Live => format!("Applied {n} pending {change_word} (live):"),
            ApplyMode::Persistent => format!("Saved {n} pending {change_word}:"),
            ApplyMode::LiveAndPersistent => {
                format!("Applied live and saved {n} pending {change_word}:")
            }
        };
        let mut lines = vec![header];
        for entry in &report.applied {
            lines.push(format!("  {} — {}", entry.name, field_summary(entry)));
        }
        if report.notes.is_empty() {
            return (lines.join("\n"), StatusKind::Success);
        }
        lines.push("Note:".to_string());
        for note in &report.notes {
            lines.push(format!("  {note}"));
        }
        return (lines.join("\n"), StatusKind::Warning);
    }
    if report.applied.is_empty() {
        let n = report.failed_change_count();
        let change_word = if n == 1 { "change" } else { "changes" };
        let mut lines = vec![format!("Failed to apply {n} pending {change_word}:")];
        for entry in &report.failed {
            lines.push(format!("  {} — {}", entry.name, one_line(&entry.error)));
        }
        return (lines.join("\n"), StatusKind::Error);
    }
    let total = report.total_change_count();
    let done = report.applied_change_count();
    let mut lines = vec![format!("Applied {done} of {total} changes")];
    lines.push("Applied:".to_string());
    for entry in &report.applied {
        lines.push(format!("  {} — {}", entry.name, field_summary(entry)));
    }
    lines.push("Failed:".to_string());
    for entry in &report.failed {
        lines.push(format!("  {} — {}", entry.name, one_line(&entry.error)));
    }
    if !report.notes.is_empty() {
        lines.push("Note:".to_string());
        for note in &report.notes {
            lines.push(format!("  {note}"));
        }
    }
    (lines.join("\n"), StatusKind::Warning)
}

fn field_summary(entry: &crate::core::AppliedEntry) -> String {
    let mut fields: Vec<&str> = entry.changes.iter().map(|c| c.field).collect();
    fields.sort_unstable();
    fields.dedup();
    if fields.is_empty() {
        "updated".to_string()
    } else {
        fields.join(", ")
    }
}

fn one_line(error: &str) -> String {
    error.lines().next().unwrap_or(error).trim().to_string()
}

#[cfg(test)]
mod focus_indicator_tests {
    use super::*;
    use crate::config::ConfigStore;
    use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
    use crate::niri::MockNiriBackend;
    use ratatui::backend::TestBackend;

    fn test_output(name: &str, x: i32) -> Output {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        Output {
            name: OutputName::from(name),
            enabled: true,
            modes: vec![mode],
            current: Some(mode),
            position: Position { x, y: 0 },
            scale: Scale(1.0),
            transform: Transform::Normal,
            make: None,
            model: None,
        }
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut text = String::new();
        for y in buf.area.y..buf.area.y + buf.area.height {
            for x in buf.area.x..buf.area.x + buf.area.width {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn focused_settings_row_and_footer_name_the_focus_target() {
        let backend =
            MockNiriBackend::new(vec![test_output("eDP-1", 0), test_output("HDMI-A-1", 1920)]);
        let dest = std::env::temp_dir().join(format!("ndm-focus-{}-readout", std::process::id()));
        std::fs::create_dir_all(&dest).unwrap();
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("simple");
        for entry in std::fs::read_dir(&src).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), dest.join(entry.file_name())).unwrap();
        }
        let core =
            Core::load(Box::new(backend), ConfigStore::new(dest.join("config.kdl"))).unwrap();
        let mut app = App::new(core).unwrap();
        app.focus = Focus::Transform;
        let mut terminal = ratatui::Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        // Fixed-width gutter marks exactly the focused row, with no color needed.
        assert_eq!(text.matches("> Transform").count(), 1, "{text}");
        // Footer names the focus target so arrows are never a surprise.
        assert!(text.contains("Focus: Transform"), "{text}");
        // Geometry is untouched: every other settings row keeps its gutter width.
        assert!(text.contains("  Resolution"), "{text}");
    }
}

#[cfg(test)]
mod apply_report_tests {
    use super::*;
    use crate::domain::PendingChange;

    fn change(field: &'static str) -> PendingChange {
        PendingChange {
            field,
            from: "a".into(),
            to: "b".into(),
        }
    }

    #[test]
    fn empty_report_is_no_changes() {
        let report = ApplyPendingReport::default();
        let (msg, kind) = format_apply_report(&report, ApplyMode::Persistent);
        assert!(msg.contains("No changes"));
        assert_eq!(kind, StatusKind::Info);
    }

    #[test]
    fn success_names_applied_outputs_not_selection() {
        let report = ApplyPendingReport {
            mode: Some(ApplyMode::Persistent),
            applied: vec![crate::core::AppliedEntry {
                name: "eDP-1".into(),
                changes: vec![change("Position")],
            }],
            failed: vec![],
            notes: vec![],
        };
        let (msg, kind) = format_apply_report(&report, ApplyMode::Persistent);
        assert!(msg.contains("eDP-1"), "{msg}");
        assert!(msg.contains('1'), "{msg}");
        assert!(!msg.contains("HDMI-A-1"), "{msg}");
        assert_eq!(kind, StatusKind::Success);
    }

    #[test]
    fn partial_reports_both_sides_as_warning() {
        let report = ApplyPendingReport {
            mode: Some(ApplyMode::Live),
            applied: vec![crate::core::AppliedEntry {
                name: "eDP-1".into(),
                changes: vec![change("Position")],
            }],
            failed: vec![crate::core::FailedEntry {
                name: "HDMI-A-1".into(),
                changes: vec![change("Scale")],
                error: "boom".into(),
            }],
            notes: vec![],
        };
        let (msg, kind) = format_apply_report(&report, ApplyMode::Live);
        assert!(msg.contains("1 of 2"), "{msg}");
        assert!(msg.contains("eDP-1"), "{msg}");
        assert!(msg.contains("HDMI-A-1"), "{msg}");
        assert_eq!(kind, StatusKind::Warning);
    }
}
