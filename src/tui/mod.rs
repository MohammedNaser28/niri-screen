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
use theme::Role;
pub use theme::{ColorChoice, Palette, PaletteKind};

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
    theme: Palette,
    cell_aspect: f64,
    viewport: Option<Fit>,
    /// Inner (cols, rows) the cached `viewport` was fitted against;
    /// a size change invalidates the fit (see `ensure_viewport`).
    viewport_inner: Option<(u16, u16)>,
    quit: bool,
}

impl App {
    pub fn new(mut core: Core, palette: Palette) -> Result<Self> {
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
            theme: palette,
            cell_aspect: 2.0,
            viewport: None,
            viewport_inner: None,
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

        self.cell_aspect = canvas::detect_cell_aspect();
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
                    Event::Resize(_, _) => {
                        self.cell_aspect = canvas::detect_cell_aspect();
                        // Any resize changes the avail rect; refit next frame
                        // (a proportional resize keeps the cell aspect, which
                        // previously left a stale launch-size fit cached).
                        if !self.interaction.is_moving() {
                            self.viewport = None;
                            self.viewport_inner = None;
                        }
                    }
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
        let left = format!(" niri Display Manager  v{ver}");
        // Mirror mode replaces the whole status; overlap and pending
        // otherwise compose side by side (each in its own role color).
        let (status_spans, status_len): (Vec<Span<'static>>, usize) =
            if self.interaction.is_mirroring() {
                let text = format!("{} mirror mode ", self.theme.glyph(theme::Glyph::Mirror));
                let len = text.chars().count();
                (
                    vec![Span::styled(text, self.theme.style(Role::Accent))],
                    len,
                )
            } else {
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut len = 0usize;
                if !self.core.layout_overlaps().is_empty() {
                    let text = format!("{} overlap ", self.theme.glyph(theme::Glyph::Error));
                    len += text.chars().count();
                    spans.push(Span::styled(text, self.theme.style(Role::Error)));
                }
                if self.core.is_dirty() {
                    let text = format!(
                        "{} {} pending ",
                        self.theme.glyph(theme::Glyph::Dirty),
                        self.core.pending_change_count()
                    );
                    len += text.chars().count();
                    spans.push(Span::styled(text, self.theme.style(Role::Pending)));
                }
                if spans.is_empty() {
                    let text = "no pending changes ".to_string();
                    len = text.chars().count();
                    spans.push(Span::styled(text, self.theme.style(Role::Muted)));
                }
                (spans, len)
            };
        let pad = (area.width as usize).saturating_sub(left.chars().count() + status_len);
        let mut spans = vec![
            Span::styled(" niri Display Manager ", self.theme.style(Role::Title)),
            Span::styled(format!(" v{ver}"), self.theme.style(Role::Muted)),
            Span::raw(" ".repeat(pad)),
        ];
        spans.extend(status_spans);
        let line = Line::from(spans);
        f.render_widget(Paragraph::new(line), area);
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect) {
        use focus::Pane;
        let focus_text = format!("Focus: {}", self.focus.name());
        let left = match self.input_mode {
            InputMode::EditingScale => "Editing scale  Enter confirm  Esc cancel".to_string(),
            InputMode::EditingX | InputMode::EditingY => {
                "Editing position  Enter confirm  Esc cancel".to_string()
            }
            InputMode::None => {
                if self.interaction.is_mirroring() {
                    "↑↓ pick target  L/S/B apply  Esc cancel".to_string()
                } else if self.interaction.is_moving() {
                    "←↑↓→ move  Shift ×10  Ctrl ×100  Enter place  Esc cancel".to_string()
                } else {
                    match self.focus.pane() {
                        Pane::Outputs => {
                            "↑↓/jk select  Space/e toggle  Enter settings  m move  c mirror  u/U revert  L/S/B apply  ? help"
                                .to_string()
                        }
                        Pane::Layout => {
                            "←↑↓→/hjkl move  f fit  Tab pane  u/U revert  L/S/B apply  ? help  q quit"
                                .to_string()
                        }
                        Pane::Settings if self.focus.is_apply() => {
                            "←→/hl pick  ↑/k back  Enter/Space apply  u/U revert  ? help  q quit"
                                .to_string()
                        }
                        Pane::Settings => {
                            "↑↓/jk row  ←→ change (h/l)  Enter edit  Esc/u/U revert  L/S/B apply  ? help"
                                .to_string()
                        }
                    }
                }
            }
        };
        let pad = (area.width as usize)
            .saturating_sub(left.chars().count() + focus_text.chars().count() + 2);
        let line = Line::from(vec![
            Span::raw(format!(" {left}")),
            Span::raw(" ".repeat(pad)),
            Span::styled(format!("{focus_text} "), self.theme.style(Role::Accent)),
        ]);
        f.render_widget(
            Paragraph::new(line).style(self.theme.style(Role::Muted)),
            area,
        );
    }

    fn draw_body(&mut self, f: &mut Frame, area: Rect) {
        let kind = classify(area);
        let panes = split_body(area, kind);
        self.hits.outputs = panes.outputs;
        self.hits.layout = panes.layout;
        self.hits.layout_inner = if panes.layout.width > 2 && panes.layout.height > 2 {
            let inner = Rect {
                x: panes.layout.x.saturating_add(1),
                y: panes.layout.y.saturating_add(1),
                width: panes.layout.width.saturating_sub(2),
                height: panes.layout.height.saturating_sub(2),
            };
            self.canvas_inner_rect(inner)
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
        let mut app = App::new(core, Palette::new(true, true)).unwrap();
        app.focus = Focus::Transform;
        let mut terminal = ratatui::Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        // Fixed-width gutter marks exactly the focused row, with no color needed.
        assert_eq!(text.matches("▸ Transform").count(), 1, "{text}");
        // Footer names the focus target so arrows are never a surprise.
        assert!(text.contains("Focus: Transform"), "{text}");
        assert!(text.contains("←→ change"), "{text}");
        // Header names the clean status on the right.
        assert!(text.contains("no pending changes"), "{text}");
        // Focused pane (Settings here) gets the double border.
        assert!(
            text.contains('╔'),
            "settings pane not double-bordered:\n{text}"
        );
        // Geometry is untouched: every other settings row keeps its gutter width.
        assert!(text.contains("  Resolution"), "{text}");
    }
}

#[cfg(test)]
mod mirror_tests {
    use super::*;
    use crate::config::ConfigStore;
    use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
    use crate::niri::{MockNiriBackend, RuntimeCall};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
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

    fn seeded(backend: MockNiriBackend) -> (MockNiriBackend, App) {
        let probe = backend.clone();
        let dest = std::env::temp_dir().join(format!(
            "ndm-tui-mirror-{}-{:p}",
            std::process::id(),
            &backend as *const _
        ));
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
        (probe, App::new(core, Palette::new(true, true)).unwrap())
    }

    fn two_outputs() -> MockNiriBackend {
        MockNiriBackend::new(vec![test_output("eDP-1", 0), test_output("HDMI-A-1", 1920)])
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn render(app: &mut App) -> String {
        let mut terminal = ratatui::Terminal::new(TestBackend::new(160, 50)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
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
    fn mirror_mode_renders_glyphs_header_panel_and_preview() {
        let (_probe, mut app) = seeded(two_outputs());
        app.handle_key(key(KeyCode::Char('c'))).unwrap();
        assert!(app.interaction.is_mirroring());
        let text = render(&mut app);
        assert!(text.contains("Pick target"), "{text}");
        assert!(text.contains("⧉ source"), "{text}");
        assert!(text.contains("⧉ target"), "{text}");
        assert!(text.contains("⧉ mirror mode"), "{text}");
        assert!(text.contains("Target keeps its own mode"), "{text}");
        assert!(text.contains("Overlap check skipped (stacking)"), "{text}");
        assert!(
            text.contains("niri may still reposition at runtime"),
            "{text}"
        );
        assert!(
            text.contains("⧉ HDMI-A-1 1920×1080"),
            "preview label:\n{text}"
        );
        assert!(text.contains('┄'), "dashed preview rect:\n{text}");
        assert!(
            text.contains("0, 0 → 1920, 0") || text.contains("1920, 0 → 0, 0"),
            "{text}"
        );
    }

    #[test]
    fn mirror_live_key_sequence_records_exactly_apply_mirror_calls() {
        let (probe, mut app) = seeded(two_outputs());
        app.handle_key(key(KeyCode::Char('c'))).unwrap();
        app.handle_key(key(KeyCode::Down)).unwrap();
        app.handle_key(key(KeyCode::Char('L'))).unwrap();
        assert!(
            !app.interaction.is_mirroring(),
            "success leaves mirror mode"
        );
        assert_eq!(
            probe.calls(),
            vec![RuntimeCall::SetPosition {
                output: "HDMI-A-1".into(),
                position: Position { x: 0, y: 0 },
            }]
        );
        // Stacked on top of the source: no overlap refusal was raised.
        assert_eq!(
            app.core.get("HDMI-A-1").unwrap().position,
            Position { x: 0, y: 0 }
        );
    }

    #[test]
    fn mirror_esc_makes_no_core_calls() {
        let (probe, mut app) = seeded(two_outputs());
        app.handle_key(key(KeyCode::Char('c'))).unwrap();
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert!(!app.interaction.is_mirroring());
        assert!(probe.calls().is_empty(), "{:?}", probe.calls());
        assert!(!app.quit);
    }

    #[test]
    fn mirror_q_cancels_without_quit_prompt() {
        let (probe, mut app) = seeded(two_outputs());
        app.handle_key(key(KeyCode::Char('c'))).unwrap();
        app.handle_key(key(KeyCode::Char('q'))).unwrap();
        assert!(!app.interaction.is_mirroring());
        assert!(!app.quit);
        assert_eq!(app.overlay, Overlay::None);
        assert!(probe.calls().is_empty());
    }

    #[test]
    fn mirror_save_failure_after_live_reports_runtime_changed_not_saved() {
        let (probe, mut app) = seeded(two_outputs().fail_reload());
        app.handle_key(key(KeyCode::Char('c'))).unwrap();
        app.handle_key(key(KeyCode::Char('B'))).unwrap();
        assert!(
            app.interaction.is_mirroring(),
            "failure stays in mirror mode"
        );
        let (msg, kind) = app.core.status().unwrap();
        assert!(msg.contains("configuration was not saved"), "{msg}");
        assert_eq!(kind, StatusKind::Warning);
        // Live step did happen before the save step failed.
        assert!(probe
            .calls()
            .iter()
            .any(|c| matches!(c, RuntimeCall::SetPosition { .. })));
    }

    #[test]
    fn mirror_apply_keeps_existing_drafts() {
        let (_probe, mut app) = seeded(two_outputs());
        app.core.draft_mut().unwrap().scale = Scale(1.25);
        app.core.recompute_dirty();
        assert_eq!(app.core.pending_change_count(), 1);
        app.handle_key(key(KeyCode::Char('c'))).unwrap();
        app.handle_key(key(KeyCode::Char('L'))).unwrap();
        assert!(!app.interaction.is_mirroring());
        assert_eq!(
            app.core.pending_change_count(),
            1,
            "pending scale draft must survive a mirror apply"
        );
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.25));
    }
}

#[cfg(test)]
mod palette_render_tests {
    use super::*;
    use crate::config::ConfigStore;
    use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
    use crate::niri::MockNiriBackend;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};

    fn test_output(name: &str, x: i32, enabled: bool) -> Output {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        Output {
            name: OutputName::from(name),
            enabled,
            modes: vec![mode],
            current: enabled.then_some(mode),
            position: Position { x, y: 0 },
            scale: Scale(1.0),
            transform: Transform::Normal,
            make: None,
            model: None,
        }
    }

    fn render_with(palette: Palette, mutate: impl FnOnce(&mut Core)) -> ratatui::buffer::Buffer {
        let backend = MockNiriBackend::new(vec![
            test_output("eDP-1", 0, true),
            test_output("HDMI-A-1", 1920, true),
            test_output("DP-1", 3840, false),
        ])
        .with_focused("eDP-1");
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dest = std::env::temp_dir().join(format!("ndm-tui-pal-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dest).unwrap();
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("simple");
        for entry in std::fs::read_dir(&src).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), dest.join(entry.file_name())).unwrap();
        }
        let mut core =
            Core::load(Box::new(backend), ConfigStore::new(dest.join("config.kdl"))).unwrap();
        mutate(&mut core);
        let mut app = App::new(core, palette).unwrap();
        if palette.color && !palette.unicode {
            // Exercise the mirror glyphs in ASCII mode too.
            app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE))
                .unwrap();
        }
        let mut terminal = ratatui::Terminal::new(TestBackend::new(160, 50)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn cells<'a>(
        buf: &'a ratatui::buffer::Buffer,
    ) -> impl Iterator<Item = &'a ratatui::buffer::Cell> + 'a {
        let mut v = Vec::new();
        for y in buf.area.y..buf.area.y + buf.area.height {
            for x in buf.area.x..buf.area.x + buf.area.width {
                v.push(&buf[(x, y)]);
            }
        }
        v.into_iter()
    }

    fn text(buf: &ratatui::buffer::Buffer) -> String {
        let mut t = String::new();
        for y in buf.area.y..buf.area.y + buf.area.height {
            for x in buf.area.x..buf.area.x + buf.area.width {
                t.push_str(buf[(x, y)].symbol());
            }
            t.push('\n');
        }
        t
    }

    fn dirty_scale(core: &mut Core) {
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
    }

    fn overlapping(core: &mut Core) {
        core.draft_mut().unwrap().position = Position { x: 1820, y: 0 };
        core.recompute_dirty();
    }

    #[test]
    fn color_on_focused_pane_cyan_dirty_yellow_overlap_red() {
        let buf = render_with(Palette::new(true, true), dirty_scale);
        assert!(
            cells(&buf).any(|c| c.symbol() == "╔" && c.fg == Color::Cyan),
            "focused pane border must be Cyan"
        );
        assert!(
            cells(&buf).any(|c| c.symbol() == "~" && c.fg == Color::Yellow),
            "dirty marker must be Yellow"
        );
        let buf = render_with(Palette::new(true, true), overlapping);
        assert!(
            cells(&buf).any(|c| c.symbol() == "∩" && c.fg == Color::Red),
            "overlap strip must be Red"
        );
        assert!(
            cells(&buf).any(|c| c.symbol() == "░" && c.fg == Color::Red),
            "overlap hatch must be Red"
        );
    }

    #[test]
    fn header_shows_overlap_and_pending_together_unless_mirroring() {
        // Dirty + overlapping draft: both header statuses appear together.
        let buf = render_with(Palette::new(true, true), overlapping);
        let header = text(&buf).lines().next().unwrap().to_string();
        assert!(header.contains("! overlap"), "{header}");
        assert!(header.contains("~ 1 pending"), "{header}");
        // Mirror mode replaces both (ASCII palette enters mirror in render_with).
        let buf = render_with(Palette::new(true, false), overlapping);
        let header = text(&buf).lines().next().unwrap().to_string();
        assert!(header.contains("mirror mode"), "{header}");
        assert!(!header.contains("overlap"), "{header}");
        assert!(!header.contains("pending"), "{header}");
    }

    #[test]
    fn color_off_no_color_anywhere_and_modifiers_carry_meaning() {
        let buf = render_with(Palette::new(false, true), dirty_scale);
        for c in cells(&buf) {
            assert_eq!(c.fg, Color::Reset, "fg leaked: {c:?} {:?}", c.symbol());
            assert_eq!(c.bg, Color::Reset, "bg leaked: {c:?} {:?}", c.symbol());
        }
        assert!(
            cells(&buf)
                .any(|c| c.symbol() == "▸"
                    && c.modifier.contains(Modifier::BOLD | Modifier::UNDERLINED)),
            "cursor glyph must be BOLD+UNDERLINED"
        );
        assert!(
            cells(&buf).any(|c| c.symbol() == "~" && c.modifier.contains(Modifier::BOLD)),
            "dirty markers must be BOLD"
        );
        let buf = render_with(Palette::new(false, true), overlapping);
        assert!(
            cells(&buf).any(|c| c.modifier.contains(Modifier::REVERSED)),
            "error cells must be REVERSED without color"
        );
        assert!(
            cells(&buf).any(|c| c.symbol() == "!" && c.modifier.contains(Modifier::REVERSED)),
            "overlap strip must be REVERSED"
        );
    }

    #[test]
    fn unicode_off_uses_ascii_fallbacks_only() {
        let buf = render_with(Palette::new(true, false), overlapping);
        let t = text(&buf);
        for ch in ['▸', '●', '○', '✓', '⧉', '░'] {
            assert!(!t.contains(ch), "unicode {ch} leaked into ASCII render");
        }
        assert!(t.contains('>'), "ascii cursor gutter:\n{t}");
        assert!(t.contains('o'), "ascii disabled marker:\n{t}");
        assert!(t.contains("= source"), "ascii mirror source:\n{t}");
        assert!(t.contains("= target"), "ascii mirror target:\n{t}");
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

#[cfg(test)]
mod ergonomics_tests {
    use super::*;
    use crate::config::ConfigStore;
    use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
    use crate::niri::{MockNiriBackend, RuntimeCall};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;

    fn multi_mode_output(name: &str, x: i32, enabled: bool) -> Output {
        let m1 = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        let m2 = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(60000),
            preferred: false,
        };
        let m3 = Mode {
            width: 1280,
            height: 720,
            refresh: MilliHz(60000),
            preferred: false,
        };
        Output {
            name: OutputName::from(name),
            enabled,
            modes: vec![m1, m2, m3],
            current: enabled.then_some(m1),
            position: Position { x, y: 0 },
            scale: Scale(1.0),
            transform: Transform::Normal,
            make: None,
            model: None,
        }
    }

    fn seeded(tag: &str, outputs: Vec<Output>) -> (MockNiriBackend, App) {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let backend = MockNiriBackend::new(outputs);
        let probe = backend.clone();
        let dest =
            std::env::temp_dir().join(format!("ndm-tui-ergo-{}-{}-{tag}", std::process::id(), n));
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
        (probe, App::new(core, Palette::new(true, true)).unwrap())
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn key_mod(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn lowercase_l_adjusts_settings_and_does_not_apply_live() {
        let (probe, mut app) = seeded(
            "lower-l",
            vec![
                multi_mode_output("eDP-1", 0, true),
                multi_mode_output("HDMI-A-1", 1920, true),
            ],
        );
        app.focus = Focus::Scale;
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.05));
        assert!(probe.calls().is_empty(), "l must not trigger live apply");

        app.handle_key(key(KeyCode::Char('h'))).unwrap();
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.0));
        assert!(!app.core.has_pending_changes());

        app.focus = Focus::Transform;
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.core.draft().unwrap().transform, Transform::R90);
        assert!(probe.calls().is_empty());

        // Lowercase s and b also must not trigger Save or Both globally.
        app.handle_key(key(KeyCode::Char('s'))).unwrap();
        app.handle_key(key(KeyCode::Char('b'))).unwrap();
        assert!(probe.calls().is_empty());
        assert_eq!(probe.reload_count(), 0);
    }

    #[test]
    fn uppercase_l_still_triggers_live_apply() {
        let (probe, mut app) = seeded("upper-l", vec![multi_mode_output("eDP-1", 0, true)]);
        app.focus = Focus::Scale;
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.05));
        assert!(probe.calls().is_empty());

        app.handle_key(key_mod(KeyCode::Char('L'), KeyModifiers::SHIFT))
            .unwrap();
        assert_eq!(
            probe.calls(),
            vec![RuntimeCall::SetScale {
                output: "eDP-1".into(),
                scale: Scale(1.05),
            }]
        );
        assert!(!app.core.has_pending_changes());
    }

    #[test]
    fn jk_and_arrows_navigate_settings_rows_without_mutating_values() {
        let (_probe, mut app) = seeded("nav-settings", vec![multi_mode_output("eDP-1", 0, true)]);
        // Enter on Outputs jumps into Settings (Resolution).
        assert_eq!(app.focus, Focus::Outputs);
        app.handle_key(key(KeyCode::Enter)).unwrap();
        assert_eq!(app.focus, Focus::Resolution);

        let before = app.core.draft().unwrap().clone();
        let expected_down = [
            Focus::Refresh,
            Focus::Scale,
            Focus::Position,
            Focus::Transform,
            Focus::Enable,
            Focus::ApplyLive,
            Focus::ApplyLive,
        ];
        for (i, want) in expected_down.into_iter().enumerate() {
            let code = if i % 2 == 0 {
                KeyCode::Char('j')
            } else {
                KeyCode::Down
            };
            app.handle_key(key(code)).unwrap();
            assert_eq!(app.focus, want, "step {i}");
        }
        assert_eq!(app.core.draft().unwrap(), &before);
        assert!(!app.core.has_pending_changes());

        // Horizontal movement switches between Apply buttons; up returns to Enable.
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.focus, Focus::ApplySave);
        app.handle_key(key(KeyCode::Right)).unwrap();
        assert_eq!(app.focus, Focus::ApplyBoth);
        app.handle_key(key(KeyCode::Char('h'))).unwrap();
        assert_eq!(app.focus, Focus::ApplySave);
        app.handle_key(key(KeyCode::Char('k'))).unwrap();
        assert_eq!(app.focus, Focus::Enable);
        app.handle_key(key(KeyCode::Up)).unwrap();
        assert_eq!(app.focus, Focus::Transform);
        assert_eq!(app.core.draft().unwrap(), &before);
    }

    #[test]
    fn cycling_settings_back_to_observed_clears_dirty_and_allows_clean_quit() {
        let (_probe, mut app) = seeded(
            "dirty-clear",
            vec![
                multi_mode_output("eDP-1", 0, true),
                multi_mode_output("HDMI-A-1", 1920, true),
            ],
        );

        // Transform forward then back.
        app.focus = Focus::Transform;
        app.handle_key(key(KeyCode::Right)).unwrap();
        assert!(app.core.has_pending_changes());
        app.handle_key(key(KeyCode::Left)).unwrap();
        assert!(!app.core.has_pending_changes());

        // Scale stepped up 3x (+0.05) then back 3x (-0.05) — no float drift.
        app.focus = Focus::Scale;
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char('l'))).unwrap();
        }
        assert!(app.core.has_pending_changes());
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char('h'))).unwrap();
        }
        assert!(!app.core.has_pending_changes());

        // Resolution forward then back.
        app.focus = Focus::Resolution;
        app.handle_key(key(KeyCode::Right)).unwrap();
        assert!(app.core.has_pending_changes());
        app.handle_key(key(KeyCode::Left)).unwrap();
        assert!(!app.core.has_pending_changes());

        // Refresh forward then back.
        app.focus = Focus::Refresh;
        app.handle_key(key(KeyCode::Right)).unwrap();
        assert!(app.core.has_pending_changes());
        app.handle_key(key(KeyCode::Left)).unwrap();
        assert!(!app.core.has_pending_changes());

        // Enable toggled off then back on.
        app.focus = Focus::Enable;
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(app.core.has_pending_changes());
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(!app.core.has_pending_changes());

        // Clean quit: q exits immediately without QuitConfirm overlay.
        app.handle_key(key(KeyCode::Char('q'))).unwrap();
        assert!(app.quit);
        assert_eq!(app.overlay, Overlay::None);
    }

    #[test]
    fn space_and_e_on_outputs_toggle_enable_with_last_output_guard() {
        let (_probe, mut app) = seeded(
            "toggle-outputs",
            vec![
                multi_mode_output("eDP-1", 0, true),
                multi_mode_output("HDMI-A-1", 1920, true),
            ],
        );
        assert_eq!(app.focus, Focus::Outputs);
        assert_eq!(app.core.selected_name(), Some("eDP-1"));

        // Disable eDP-1 via Space (HDMI-A-1 is still enabled).
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(!app.core.draft().unwrap().enabled);
        assert!(app.core.has_pending_changes());

        // Select HDMI-A-1 and try disabling it via 'e': must be refused because
        // eDP-1 is already disabled in draft.
        app.handle_key(key(KeyCode::Down)).unwrap();
        assert_eq!(app.core.selected_name(), Some("HDMI-A-1"));
        app.handle_key(key(KeyCode::Char('e'))).unwrap();
        assert!(
            app.core.draft().unwrap().enabled,
            "cannot disable last enabled output"
        );
        let (msg, kind) = app.core.status().unwrap();
        assert!(msg.contains("last enabled output"), "{msg}");
        assert_eq!(kind, StatusKind::Error);

        // Re-enable eDP-1 via Space returns to clean state.
        app.handle_key(key(KeyCode::Up)).unwrap();
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(app.core.draft().unwrap().enabled);
        assert!(!app.core.has_pending_changes());
    }

    #[test]
    fn u_reverts_selected_output_only_and_upper_u_reverts_all() {
        let (_probe, mut app) = seeded(
            "revert-u",
            vec![
                multi_mode_output("eDP-1", 0, true),
                multi_mode_output("HDMI-A-1", 1920, true),
            ],
        );
        // Edit eDP-1 scale.
        app.focus = Focus::Scale;
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.05));

        // Switch to HDMI-A-1 and edit transform.
        app.focus = Focus::Outputs;
        app.handle_key(key(KeyCode::Down)).unwrap();
        app.focus = Focus::Transform;
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.core.pending_change_count(), 2);

        // Lowercase 'u' reverts only HDMI-A-1, preserving eDP-1's parked draft.
        app.handle_key(key(KeyCode::Char('u'))).unwrap();
        assert_eq!(app.core.draft().unwrap().transform, Transform::Normal);
        assert_eq!(app.core.draft_for("eDP-1").unwrap().scale, Scale(1.05));
        assert_eq!(app.core.pending_change_count(), 1);
        let (msg, kind) = app.core.status().unwrap();
        assert_eq!(msg, "Reverted HDMI-A-1");
        assert_eq!(kind, StatusKind::Info);

        // Calling 'u' again on clean HDMI-A-1 reports no changes.
        app.handle_key(key(KeyCode::Char('u'))).unwrap();
        assert_eq!(app.core.status().unwrap().0, "No changes to revert");

        // Re-edit HDMI-A-1, then uppercase 'U' reverts both outputs.
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.core.pending_change_count(), 2);
        app.handle_key(key_mod(KeyCode::Char('U'), KeyModifiers::SHIFT))
            .unwrap();
        assert!(!app.core.has_pending_changes());
        assert_eq!(app.core.pending_change_count(), 0);
        assert_eq!(app.core.draft_for("eDP-1"), None);
        let (msg, kind) = app.core.status().unwrap();
        assert_eq!(msg, "Reverted all pending changes");
        assert_eq!(kind, StatusKind::Info);
    }

    #[test]
    fn mouse_wheel_over_settings_field_adjusts_value_and_recomputes_dirty() {
        let (_probe, mut app) = seeded("wheel-settings", vec![multi_mode_output("eDP-1", 0, true)]);
        // Draw once so hit rects for Settings fields are populated.
        let mut terminal = ratatui::Terminal::new(TestBackend::new(140, 40)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();

        let scale_rect = app
            .hits
            .fields
            .iter()
            .find(|(f, _)| *f == Focus::Scale)
            .map(|(_, r)| *r)
            .expect("Scale hit rect");
        let scroll_up = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: scale_rect.x + 1,
            row: scale_rect.y,
            modifiers: KeyModifiers::NONE,
        };
        let scroll_down = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: scale_rect.x + 1,
            row: scale_rect.y,
            modifiers: KeyModifiers::NONE,
        };

        app.handle_mouse(scroll_up).unwrap();
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.05));
        assert!(app.core.has_pending_changes());

        app.handle_mouse(scroll_down).unwrap();
        assert_eq!(app.core.draft().unwrap().scale, Scale(1.0));
        assert!(!app.core.has_pending_changes());

        // Also check Transform wheel step.
        let tf_rect = app
            .hits
            .fields
            .iter()
            .find(|(f, _)| *f == Focus::Transform)
            .map(|(_, r)| *r)
            .expect("Transform hit rect");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: tf_rect.x + 1,
            row: tf_rect.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
        assert_eq!(app.core.draft().unwrap().transform, Transform::R90);
        assert!(app.core.has_pending_changes());
    }
}
