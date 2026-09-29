use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use super::focus::Focus;
use super::layout::contains;
use super::theme::Theme;
use super::App;
use crate::domain::pending_changes;

impl App {
    pub(super) fn draw_outputs(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        let active = self.focus == Focus::Outputs;
        let dirty = self.core.is_dirty();
        let title = if dirty { " Displays  * " } else { " Displays " };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border(active));
        let inner = block.inner(area);
        f.render_widget(block, area);

        self.hits.list_rows.clear();
        let niri_focus = self.core.focused().map(str::to_string);
        let selected = self.core.selected_name().map(str::to_string);
        let compact = inner.height < 8;
        let mut y = inner.y;
        for (idx, output) in self.core.outputs().iter().enumerate() {
            if y >= inner.bottom() {
                break;
            }
            let is_sel = selected.as_deref() == Some(output.name.as_str());
            let is_focus = niri_focus.as_deref() == Some(output.name.as_str());
            let draft = self.core.draft_for(output.name.as_str());
            let out_dirty = draft
                .map(|d| !pending_changes(output, d).is_empty())
                .unwrap_or(false);
            let style = theme.output_style(is_sel, is_focus);
            let name = output_row_text(output.name.as_str(), output.enabled, is_focus, out_dirty);
            let row_h = if compact { 1 } else { 3 };
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: row_h.min(inner.bottom().saturating_sub(y)),
            };
            self.hits.list_rows.push((idx, row));

            // No selection prefix: every row starts at the same x whether it
            // is normal, selected, focused, or any combination. State is
            // communicated by `style` alone.
            f.render_widget(
                Paragraph::new(Line::from(vec![Span::styled(name, style)])),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
            if !compact && y < inner.bottom() {
                let mode = self
                    .core
                    .draft_for(output.name.as_str())
                    .and_then(|d| d.mode)
                    .or(output.current);
                let line = match mode {
                    Some(m) => format!(
                        "  {}x{}  {}",
                        m.width,
                        m.height,
                        m.refresh.format_hz_compact()
                    ),
                    None => "  off".to_string(),
                };
                f.render_widget(
                    Paragraph::new(line).style(theme.muted),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
                y = y.saturating_add(1);
            }
            if !compact && y < inner.bottom() {
                let scale = self
                    .core
                    .draft_for(output.name.as_str())
                    .map(|d| d.scale.0)
                    .unwrap_or(output.scale.0);
                f.render_widget(
                    Paragraph::new(format!("  scale {scale:.2}")).style(theme.muted),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
                y = y.saturating_add(1);
            }
        }
    }

    pub(super) fn hit_output_list(&self, col: u16, row: u16) -> Option<usize> {
        self.hits
            .list_rows
            .iter()
            .find(|(_, r)| contains(*r, col, row))
            .map(|(i, _)| *i)
    }
}

/// Display-list row text. Pure function of output state: selection never
/// alters geometry, so there is no `>` prefix and no selection-dependent
/// indentation. State markers (`focused`, dirty `*`) are fixed trailing
/// suffixes; every row starts at the same x-coordinate.
pub(super) fn output_row_text(
    name: &str,
    enabled: bool,
    niri_focused: bool,
    dirty: bool,
) -> String {
    let mark = if enabled { "*" } else { "o" };
    let mut s = format!("{mark} {name}");
    if niri_focused {
        s.push_str("  focused");
    }
    if dirty {
        s.push_str(" *");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::output_row_text;

    #[test]
    fn row_text_has_no_selection_prefix() {
        for (focused, dirty) in [(false, false), (true, false), (false, true), (true, true)] {
            let text = output_row_text("eDP-1", true, focused, dirty);
            assert!(!text.starts_with('>'), "selection prefix leaked: {text:?}");
            assert!(!text.starts_with(' '), "selection padding leaked: {text:?}");
            assert!(text.starts_with("* eDP-1"), "{text:?}");
        }
    }

    #[test]
    fn row_geometry_is_identical_across_states() {
        // The x-start of every row is column 0 of the returned string;
        // selection/focus may only append trailing markers.
        let plain = output_row_text("HDMI-A-1", true, false, false);
        let styled = output_row_text("HDMI-A-1", true, true, true);
        assert!(styled.starts_with(&plain));
        assert_eq!(&plain[..8], "* HDMI-A");
        assert_eq!(&styled[..8], "* HDMI-A");
    }

    #[test]
    fn disabled_marker_keeps_same_offset() {
        assert_eq!(output_row_text("DP-1", false, false, false), "o DP-1");
        assert_eq!(
            output_row_text("DP-1", false, true, false),
            "o DP-1  focused"
        );
    }

    /// Render-level check: at common terminal sizes, every display-list row
    /// starts at the same x whether it is selected, focused, dirty, or any
    /// combination — and no `>` selection prefix is rendered anywhere.
    #[test]
    fn list_rows_share_x_across_selection_and_focus_at_common_sizes() {
        use crate::config::ConfigStore;
        use crate::core::Core;
        use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
        use crate::niri::MockNiriBackend;
        use ratatui::backend::TestBackend;

        fn output(name: &str, x: i32) -> Output {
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

        fn fixture_store(tag: &str) -> (std::path::PathBuf, ConfigStore) {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let dest = std::env::temp_dir().join(format!(
                "ndm-tui-geom-{}-{}-{tag}",
                std::process::id(),
                n
            ));
            let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("simple");
            std::fs::create_dir_all(&dest).unwrap();
            for entry in std::fs::read_dir(&src).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), dest.join(entry.file_name())).unwrap();
            }
            let root = dest.join("config.kdl");
            (dest, ConfigStore::new(root))
        }

        fn row_xs(buf: &ratatui::buffer::Buffer) -> (Vec<u16>, bool) {
            let area = buf.area;
            let mut xs = Vec::new();
            let mut saw_prefix = false;
            for y in area.y..area.y + area.height {
                let mut line = String::new();
                for x in area.x..area.x + area.width {
                    line.push_str(buf[(x, y)].symbol());
                }
                if line.contains("> * ") || line.contains("> o ") {
                    saw_prefix = true;
                }
                for name in ["* eDP-1", "* HDMI-A-1"] {
                    if let Some(i) = line.find(name) {
                        xs.push(area.x + u16::try_from(i).unwrap());
                    }
                }
            }
            (xs, saw_prefix)
        }

        for (w, h) in [(80u16, 24u16), (100, 30), (120, 40), (160, 50)] {
            for select in ["eDP-1", "HDMI-A-1"] {
                let backend =
                    MockNiriBackend::new(vec![output("eDP-1", 0), output("HDMI-A-1", 1920)])
                        .with_focused("eDP-1");
                let (_dir, store) = fixture_store("geom");
                let mut core = Core::load(Box::new(backend), store).unwrap();
                // Make eDP-1 dirty so focused+dirty and plain rows coexist.
                core.draft_mut().unwrap().position = Position { x: 10, y: 20 };
                core.recompute_dirty();
                assert!(core.select_name(select));
                let mut app = super::super::App::new(core).unwrap();
                let backend = TestBackend::new(w, h);
                let mut terminal = ratatui::Terminal::new(backend).unwrap();
                terminal.draw(|f| app.draw(f)).unwrap();
                let (xs, saw_prefix) = row_xs(terminal.backend().buffer());
                assert_eq!(xs.len(), 2, "{w}x{h} select={select}: {xs:?}");
                assert_eq!(xs[0], xs[1], "{w}x{h} select={select}: rows differ in x");
                assert!(!saw_prefix, "{w}x{h} select={select}: `>` prefix rendered");
            }
        }
    }

    /// Overlap UX: the settings pane warns while editing, the overlapping
    /// monitor keeps its rectangle but gets the warning border, and Apply
    /// is refused without touching any backend.
    #[test]
    fn overlap_warning_rendered_and_apply_refused() {
        use crate::config::ConfigStore;
        use crate::core::{ApplyMode, Core};
        use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
        use crate::niri::MockNiriBackend;
        use ratatui::backend::TestBackend;
        use ratatui::style::Color;

        fn output(name: &str, x: i32) -> Output {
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

        let backend = MockNiriBackend::new(vec![output("eDP-1", 0), output("HDMI-A-1", 1920)]);
        let probe = backend.clone();
        let dest =
            std::env::temp_dir().join(format!("ndm-tui-overlap-{}-warn", std::process::id()));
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
        // eDP-1 0..1920 moved to 1820..3740: 100px into HDMI-A-1.
        core.draft_mut().unwrap().position = Position { x: 1820, y: 0 };
        core.recompute_dirty();
        assert_eq!(core.layout_overlaps().len(), 1);

        let mut app = super::super::App::new(core).unwrap();
        let mut terminal = ratatui::Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        let mut warned_border = false;
        for y in buf.area.y..buf.area.y + buf.area.height {
            for x in buf.area.x..buf.area.x + buf.area.width {
                let cell = &buf[(x, y)];
                text.push_str(cell.symbol());
                if ["╔", "═", "║", "╗", "╚", "╝"].contains(&cell.symbol())
                    && cell.fg == Color::Yellow
                {
                    warned_border = true;
                }
            }
            text.push('\n');
        }
        assert!(text.contains("! Overlap"), "{text}");
        assert!(text.contains("eDP-1 overlaps HDMI-A-1"), "{text}");
        assert!(warned_border, "overlapping monitor kept default border");
        // No fill: covered at style level, but the rectangles must still be
        // single double/single borders with identical geometry — the
        // rectangle test in canvas.rs pins the geometry side.

        let err = app.core.apply_pending(ApplyMode::Persistent).unwrap_err();
        assert!(format!("{err:#}").contains("Cannot apply layout"));
        assert!(probe.calls().is_empty());
        assert_eq!(probe.reload_count(), 0);
    }
}
