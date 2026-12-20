use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::focus::Focus;
use super::layout::contains;
use super::theme::{Glyph, Palette, Role};
use super::App;
use crate::domain::pending_changes;

impl App {
    pub(super) fn draw_outputs(&mut self, f: &mut Frame, area: Rect, theme: &Palette) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        let active = self.focus == Focus::Outputs;
        let dirty = self.core.is_dirty();
        let mirror = self.interaction.mirror().cloned();
        let title = if mirror.is_some() {
            " Pick target ".to_string()
        } else if dirty {
            format!(" Displays {} ", theme.glyph(Glyph::Dirty))
        } else {
            " Displays ".to_string()
        };
        let block = theme.pane_block(title, active);
        let inner = block.inner(area);
        f.render_widget(block, area);

        self.hits.list_rows.clear();
        let niri_focus = self.core.focused().map(str::to_string);
        let selected = self.core.selected_name().map(str::to_string);
        let overlaps = self.core.layout_overlaps();
        let overlapping: std::collections::HashSet<&str> = overlaps
            .iter()
            .flat_map(|o| [o.first.as_str(), o.second.as_str()])
            .collect();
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
            let is_source = mirror
                .as_ref()
                .is_some_and(|m| m.source == output.name.as_str());
            let is_target = mirror
                .as_ref()
                .is_some_and(|m| Some(m.target_idx) == Some(idx));
            let mut style = theme.output_style(is_sel, is_focus);
            if is_target {
                style = theme.style(Role::Cursor);
            } else if is_source {
                style = theme.style(Role::Accent);
            } else if out_dirty && !is_sel {
                style = theme.style(Role::Pending);
            }
            let in_overlap = overlapping.contains(output.name.as_str());
            let mirror_label = if is_source {
                Some("source")
            } else if is_target {
                Some("target")
            } else {
                None
            };
            let name = output_row_text(
                theme,
                output.name.as_str(),
                output.enabled,
                is_focus,
                out_dirty,
                in_overlap,
                mirror_label,
            );
            let row_h = if compact { 1 } else { 3 };
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: row_h.min(inner.bottom().saturating_sub(y)),
            };
            self.hits.list_rows.push((idx, row));

            // Fixed 2-column gutter: the cursor glyph on the selected row,
            // spaces elsewhere, so the name starts at the same x for every
            // row state. Dirty values render in Pending.
            let gutter = if is_sel || is_target {
                format!("{} ", theme.glyph(Glyph::Cursor))
            } else {
                "  ".to_string()
            };
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(gutter, theme.style(Role::Cursor)),
                    Span::styled(name, style),
                ])),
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
                        "    {}x{}  {}",
                        m.width,
                        m.height,
                        m.refresh.format_hz_compact()
                    ),
                    None => "    off".to_string(),
                };
                let sub = if out_dirty {
                    theme.style(Role::Pending)
                } else {
                    theme.style(Role::Muted)
                };
                f.render_widget(
                    Paragraph::new(line).style(sub),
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
                let sub = if out_dirty {
                    theme.style(Role::Pending)
                } else {
                    theme.style(Role::Muted)
                };
                f.render_widget(
                    Paragraph::new(format!("    scale {scale:.2}")).style(sub),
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
        // Legend: two lines at the bottom of the pane, only when rows
        // left them free. Items are atomic (never clipped mid-item).
        let lines = legend_lines(theme, inner.width);
        if lines.len() == 2 && inner.height >= 5 {
            let top = inner.bottom().saturating_sub(2);
            if y <= top {
                for (i, line) in lines.iter().enumerate() {
                    f.render_widget(
                        Paragraph::new(line.clone()).style(theme.style(Role::Muted)),
                        Rect {
                            x: inner.x,
                            y: top.saturating_add(i as u16),
                            width: inner.width,
                            height: 1,
                        },
                    );
                }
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

/// Legend lines for the Displays pane: exactly
/// `● niri focus  ~ draft` and `! overlap  ⧉ mirror`. Items are atomic —
/// an item is included only whole, and only while it fits. Below inner
/// width 22 the legend is dropped entirely.
pub(super) fn legend_lines(palette: &Palette, width: u16) -> Vec<String> {
    if width < 22 {
        return Vec::new();
    }
    let w = width as usize;
    let join_atomic = |items: &[String]| -> String {
        let mut line = String::new();
        let mut used = 0usize;
        for item in items {
            let item_w = item.chars().count();
            let extra = if used == 0 { item_w } else { 2 + item_w };
            if used + extra > w {
                break;
            }
            if used > 0 {
                line.push_str("  ");
            }
            line.push_str(item);
            used += extra;
        }
        line
    };
    vec![
        join_atomic(&[
            format!("{} niri focus", palette.glyph(Glyph::Focused)),
            format!("{} draft", palette.glyph(Glyph::Dirty)),
        ]),
        join_atomic(&[
            format!("{} overlap", palette.glyph(Glyph::Error)),
            format!("{} mirror", palette.glyph(Glyph::Mirror)),
        ]),
    ]
}

/// Display-list row text after the gutter. Pure function of output state:
/// disabled outputs get the `○` prefix; `●` (niri-focused), `~` (draft
/// dirty) and `!` (overlap) are fixed trailing suffixes, so the name
/// starts at the same offset for every enabled row.
pub(super) fn output_row_text(
    palette: &Palette,
    name: &str,
    enabled: bool,
    niri_focused: bool,
    dirty: bool,
    overlap: bool,
    mirror_label: Option<&str>,
) -> String {
    let mut s = if enabled {
        name.to_string()
    } else {
        format!("{} {name}", palette.glyph(Glyph::Disabled))
    };
    if niri_focused {
        s.push_str(&format!(" {}", palette.glyph(Glyph::Focused)));
    }
    if dirty {
        s.push_str(&format!(" {}", palette.glyph(Glyph::Dirty)));
    }
    if overlap {
        s.push_str(&format!(" {}", palette.glyph(Glyph::Error)));
    }
    if let Some(label) = mirror_label {
        s.push_str(&format!(" {} {label}", palette.glyph(Glyph::Mirror)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::output_row_text;
    use crate::tui::theme::Palette;

    fn pal() -> Palette {
        Palette::new(true, true)
    }

    #[test]
    fn row_text_marks_state_after_the_name() {
        let p = pal();
        assert_eq!(
            output_row_text(&p, "eDP-1", true, false, false, false, None),
            "eDP-1"
        );
        assert_eq!(
            output_row_text(&p, "eDP-1", true, true, false, false, None),
            "eDP-1 ●"
        );
        assert_eq!(
            output_row_text(&p, "eDP-1", true, false, true, false, None),
            "eDP-1 ~"
        );
        assert_eq!(
            output_row_text(&p, "eDP-1", true, false, false, true, None),
            "eDP-1 !"
        );
        assert_eq!(
            output_row_text(&p, "eDP-1", true, true, true, true, None),
            "eDP-1 ● ~ !"
        );
    }

    #[test]
    fn row_geometry_is_identical_across_states() {
        // Enabled rows always start with the name; state only appends.
        let p = pal();
        let plain = output_row_text(&p, "HDMI-A-1", true, false, false, false, None);
        let styled = output_row_text(&p, "HDMI-A-1", true, true, true, true, None);
        assert!(styled.starts_with(&plain));
    }

    #[test]
    fn disabled_marker_is_the_only_prefix() {
        let p = pal();
        assert_eq!(
            output_row_text(&p, "DP-1", false, false, false, false, None),
            "○ DP-1"
        );
        assert_eq!(
            output_row_text(&p, "DP-1", false, true, false, false, None),
            "○ DP-1 ●"
        );
    }

    /// Render-level check: at common terminal sizes, every display-list row
    /// name starts at the same x whether it is selected, focused, dirty, or
    /// any combination (the fixed gutter carries the cursor glyph).
    #[test]
    fn list_rows_share_x_across_selection_and_focus_at_common_sizes() {
        use crate::config::ConfigStore;
        use crate::core::Core;
        use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
        use crate::niri::MockNiriBackend;
        use ratatui::backend::TestBackend;
        use ratatui::layout::Rect;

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
            // Scan only the outputs pane rect: the same names also appear
            // as canvas labels and in the settings title.
            let body = Rect::new(
                buf.area.x,
                buf.area.y + 1,
                buf.area.width,
                buf.area.height.saturating_sub(2),
            );
            let panes =
                super::super::layout::split_body(body, super::super::layout::classify(body));
            let rect = panes.outputs;
            let mut xs = Vec::new();
            let mut saw_prefix = false;
            for y in rect.y..rect.y + rect.height {
                let mut line = String::new();
                for x in rect.x..rect.x + rect.width {
                    let sym = buf[(x, y)].symbol();
                    if sym == "▸" && x + 2 < rect.x + rect.width && buf[(x + 2, y)].symbol() == "○"
                    {
                        saw_prefix = true;
                    }
                    line.push_str(sym);
                }
                for name in ["eDP-1", "HDMI-A-1"] {
                    if let Some(i) = line.find(name) {
                        xs.push(rect.x + u16::try_from(line[..i].chars().count()).unwrap());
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
                let mut app = super::super::App::new(core, Palette::new(true, true)).unwrap();
                let backend = TestBackend::new(w, h);
                let mut terminal = ratatui::Terminal::new(backend).unwrap();
                terminal.draw(|f| app.draw(f)).unwrap();
                let (xs, saw_prefix) = row_xs(terminal.backend().buffer());
                assert_eq!(xs.len(), 2, "{w}x{h} select={select}: {xs:?}");
                assert_eq!(xs[0], xs[1], "{w}x{h} select={select}: rows differ in x");
                assert!(
                    !saw_prefix,
                    "{w}x{h} select={select}: stray prefix rendered"
                );
            }
        }
    }

    #[test]
    fn legend_lines_are_atomic_and_width_gated() {
        let p = pal();
        // Below 22 the legend is dropped entirely.
        assert!(super::legend_lines(&p, 20).is_empty());
        let line1 = format!(
            "{} niri focus  {} draft",
            p.glyph(super::super::theme::Glyph::Focused),
            p.glyph(super::super::theme::Glyph::Dirty)
        );
        let line2 = format!(
            "{} overlap  {} mirror",
            p.glyph(super::super::theme::Glyph::Error),
            p.glyph(super::super::theme::Glyph::Mirror)
        );
        for w in [22u16, 26, 28] {
            let lines = super::legend_lines(&p, w);
            assert_eq!(lines, vec![line1.clone(), line2.clone()], "width {w}");
            for line in &lines {
                assert!(
                    line.chars().count() <= w as usize,
                    "line exceeds inner width {w}: {line:?}"
                );
            }
        }
        // Even at the minimum width both items are whole (never clipped).
        let lines = super::legend_lines(&p, 22);
        assert!(lines[0].ends_with("draft"), "{:?}", lines[0]);
        assert!(lines[1].ends_with("mirror"), "{:?}", lines[1]);
    }

    /// Each glyph renders for exactly its one meaning: cursor `▸` on the
    /// selected row, `●` niri-focused, `~` dirty, `!` overlap, `○`
    /// disabled, and `✓` on the current refresh rate in Settings.
    #[test]
    fn glyphs_render_for_their_single_meaning() {
        use crate::config::ConfigStore;
        use crate::core::Core;
        use crate::domain::{MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
        use crate::niri::MockNiriBackend;
        use ratatui::backend::TestBackend;

        fn output(name: &str, x: i32, enabled: bool) -> Output {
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

        let backend = MockNiriBackend::new(vec![
            output("eDP-1", 0, true),
            output("HDMI-A-1", 1920, true),
            output("DP-1", 3840, false),
        ])
        .with_focused("eDP-1");
        let dest = std::env::temp_dir().join(format!("ndm-tui-glyphs-{}", std::process::id()));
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
        // eDP-1 dirty and overlapping HDMI-A-1.
        core.draft_mut().unwrap().position = Position { x: 1820, y: 0 };
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        let mut app = super::super::App::new(core, Palette::new(true, true)).unwrap();
        let mut terminal = ratatui::Terminal::new(TestBackend::new(140, 40)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        for y in buf.area.y..buf.area.y + buf.area.height {
            for x in buf.area.x..buf.area.x + buf.area.width {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("▸ eDP-1"), "cursor glyph:\n{text}");
        assert!(
            text.contains("eDP-1 ● ~ !"),
            "focused/dirty/overlap:\n{text}"
        );
        assert!(text.contains("○ DP-1"), "disabled glyph:\n{text}");
        assert!(text.contains("144 Hz ✓"), "current rate:\n{text}");
        assert!(!text.contains('*'), "legacy `*` marker leaked:\n{text}");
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

        let mut app = super::super::App::new(core, Palette::new(true, true)).unwrap();
        let mut terminal = ratatui::Terminal::new(TestBackend::new(160, 50)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        let mut warned_border = false;
        let mut saw_hatch = false;
        for y in buf.area.y..buf.area.y + buf.area.height {
            for x in buf.area.x..buf.area.x + buf.area.width {
                let cell = &buf[(x, y)];
                text.push_str(cell.symbol());
                if ["╔", "═", "║", "╗", "╚", "╝"].contains(&cell.symbol()) && cell.fg == Color::Red
                {
                    warned_border = true;
                }
                if cell.symbol() == "░" {
                    saw_hatch = true;
                }
            }
            text.push('\n');
        }
        assert!(text.contains("! Layout overlaps"), "{text}");
        assert!(text.contains("eDP-1 ∩ HDMI-A-1"), "{text}");
        let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            flat.contains("Applyisrefused:niriwouldsilently")
                && flat.contains("repositionoutputs."),
            "{text}"
        );
        assert!(text.contains("blocked until layout is valid"), "{text}");
        assert!(warned_border, "overlapping monitor kept default border");
        assert!(saw_hatch, "overlap intersection not hatched:\n{text}");
        assert!(
            text.contains('┆'),
            "ghost outline of pre-draft rect missing:\n{text}"
        );
        assert!(
            text.contains("! eDP-1 ∩ HDMI-A-1"),
            "overlap strip:\n{text}"
        );
        assert!(
            text.contains("· ! overlap"),
            "overlap title marker:\n{text}"
        );

        let err = app.core.apply_pending(ApplyMode::Persistent).unwrap_err();
        assert!(format!("{err:#}").contains("Cannot apply layout"));
        assert!(probe.calls().is_empty());
        assert_eq!(probe.reload_count(), 0);
    }
}
