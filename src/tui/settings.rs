use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::focus::Focus;
use super::layout::contains;
use super::theme::{Glyph, Palette, Role};
use super::App;
use crate::core::{ApplyMode, StatusKind};
use crate::domain::{pending_changes, unique_resolutions};

impl App {
    pub(super) fn draw_settings(&mut self, f: &mut Frame, area: Rect, theme: &Palette) {
        if area.width < 8 || area.height < 4 {
            return;
        }
        if self.interaction.is_mirroring() {
            self.draw_mirror_panel(f, area, theme);
            return;
        }
        let name = self.core.selected_name().unwrap_or("?");
        let dirty_mark = if self.core.is_dirty() {
            format!(" {}", theme.glyph(Glyph::Dirty))
        } else {
            String::new()
        };
        let title = format!(" {name}{dirty_mark} ");
        let block = theme.pane_block(
            title,
            matches!(self.focus.pane(), super::focus::Pane::Settings),
        );
        let inner = block.inner(area);
        f.render_widget(block, area);

        let Some(draft) = self.core.draft() else {
            return;
        };
        let Some(output) = self.core.selected() else {
            return;
        };
        let pending = pending_changes(output, draft);
        let by_field: std::collections::HashMap<&str, &crate::domain::PendingChange> =
            pending.iter().map(|c| (c.field, c)).collect();
        let mode = draft.mode.or(output.current);
        let res = mode
            .map(|m| format!("{} x {}", m.width, m.height))
            .unwrap_or_else(|| "n/a".into());
        let refresh = mode
            .map(|m| {
                let mut s = m.refresh.format_hz_compact();
                if output.current.map(|c| c.refresh) == Some(m.refresh) {
                    s.push_str(&format!(" {}", theme.glyph(Glyph::CurrentRate)));
                }
                s
            })
            .unwrap_or_else(|| "n/a".into());
        let scale_text = match self.input_mode {
            super::InputMode::EditingScale => format!("{}_", self.edit_buffer),
            _ => format!("{:.2}", draft.scale.0),
        };
        let pos_text = match self.input_mode {
            super::InputMode::EditingX => format!("{}_ , {}", self.edit_buffer, draft.position.y),
            super::InputMode::EditingY => format!("{}, {}_", draft.position.x, self.edit_buffer),
            _ => format!("{}, {}", draft.position.x, draft.position.y),
        };
        let enabled = if draft.enabled { "Yes" } else { "No" };
        let nres = unique_resolutions(&output.modes).len();

        // (focus, 11-char label, clean value, pending field name)
        let rows: [(Focus, &str, String, &str); 6] = [
            (
                Focus::Resolution,
                "Resolution",
                if nres > 1 {
                    format!("{res}   < >")
                } else {
                    res.clone()
                },
                "Resolution",
            ),
            (Focus::Refresh, "Refresh", refresh, "Refresh"),
            (Focus::Scale, "Scale", scale_text, "Scale"),
            (Focus::Position, "Position", pos_text, "Position"),
            (
                Focus::Transform,
                "Transform",
                draft.transform.display().to_string(),
                "Transform",
            ),
            (Focus::Enable, "Enabled", enabled.to_string(), "Enabled"),
        ];

        let mut y = inner.y;
        self.hits.fields.clear();
        for (focus, label, value, field) in &rows {
            if y >= inner.bottom() {
                break;
            }
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            };
            self.hits.fields.push((*focus, row));
            let focused = self.focus == *focus;
            let change = by_field.get(field);
            // 2-column gutter: cursor glyph, then dirty glyph. Geometry is
            // fixed whether focused/dirty or not.
            let gutter = [
                Span::styled(
                    if focused {
                        theme.glyph(Glyph::Cursor).to_string()
                    } else {
                        " ".to_string()
                    },
                    theme.style(Role::Cursor),
                ),
                Span::styled(
                    if change.is_some() {
                        theme.glyph(Glyph::Dirty).to_string()
                    } else {
                        " ".to_string()
                    },
                    theme.style(Role::Pending),
                ),
            ];
            let label_style = if focused {
                theme.style(Role::Cursor)
            } else {
                theme.style(Role::Body)
            };
            let mut spans: Vec<Span> = vec![
                gutter[0].clone(),
                gutter[1].clone(),
                Span::styled(format!("{label:<11}"), label_style),
            ];
            match change {
                Some(ch) => {
                    spans.push(Span::styled(
                        format!("{} → ", ch.from),
                        theme.style(Role::Muted),
                    ));
                    spans.push(Span::styled(ch.to.clone(), theme.style(Role::Pending)));
                }
                None => {
                    spans.push(Span::styled(value.clone(), label_style));
                }
            }
            f.render_widget(Paragraph::new(Line::from(spans)), row);
            y = y.saturating_add(1);
        }

        // Pending list under a rule, grouped by output.
        if y < inner.bottom() {
            let rule: String = "─".repeat(inner.width as usize);
            f.render_widget(
                Paragraph::new(rule).style(theme.style(Role::Muted)),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
        }
        let pending = self.core.pending_per_output();
        let clean = pending.is_empty() && self.core.layout_overlaps().is_empty();
        for (out_name, changes) in pending {
            if y >= inner.bottom() {
                break;
            }
            f.render_widget(
                Paragraph::new(out_name).style(theme.style(Role::Muted)),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
            for ch in &changes {
                if y >= inner.bottom() {
                    break;
                }
                let line = format!(
                    " {} {:<8} {} → {}",
                    theme.glyph(Glyph::Dirty),
                    ch.field.to_lowercase(),
                    ch.from,
                    ch.to
                );
                f.render_widget(
                    Paragraph::new(line).style(theme.style(Role::Pending)),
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

        // Clean state: say so explicitly in the Pending section rather
        // than leaving the rule followed by blank space.
        if clean {
            if y < inner.bottom() {
                f.render_widget(
                    Paragraph::new("Pending").style(theme.style(Role::Muted)),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
                y = y.saturating_add(1);
            }
            if y < inner.bottom() {
                f.render_widget(
                    Paragraph::new("  none · in sync with niri").style(theme.style(Role::Ok)),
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

        // Draft-layout overlap warning: Niri would silently reposition
        // overlapping outputs, so Apply refuses the layout.
        let overlaps = self.core.layout_overlaps();
        if !overlaps.is_empty() && y < inner.bottom() {
            f.render_widget(
                Paragraph::new(format!("{} Layout overlaps", theme.glyph(Glyph::Error)))
                    .style(theme.style(Role::Error)),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
            for ov in overlaps.iter().take(2) {
                if y >= inner.bottom() {
                    break;
                }
                f.render_widget(
                    Paragraph::new(format!(
                        "{} ∩ {}  {}×{} px",
                        ov.first, ov.second, ov.overlap.x_overlap, ov.overlap.y_overlap,
                    ))
                    .style(theme.style(Role::Error)),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: 1,
                    },
                );
                y = y.saturating_add(1);
            }
            if y < inner.bottom() {
                let h = (inner.bottom() - y).min(2);
                f.render_widget(
                    Paragraph::new("Apply is refused: niri would silently reposition outputs.")
                        .style(theme.style(Role::Muted))
                        .wrap(ratatui::widgets::Wrap { trim: true }),
                    Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: h,
                    },
                );
                y = y.saturating_add(h);
            }
        }

        // Apply row: the key labels stay visible in every state. Idle and
        // blocked render them muted with the reason below; ready renders
        // them in Accent with the hint line.
        let total = self.core.pending_change_count();
        self.hits.apply = [Rect::default(); 3];
        if y < inner.bottom() {
            y = y.saturating_add(1);
        }
        if y < inner.bottom() {
            let ready = total > 0 && overlaps.is_empty();
            let base = if ready {
                theme.style(Role::Accent)
            } else {
                theme.style(Role::Muted)
            };
            let labels = [
                (Focus::ApplyLive, "[L] Live"),
                (Focus::ApplySave, "[S] Save"),
                (Focus::ApplyBoth, "[B] Both"),
            ];
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            };
            let mut spans = vec![Span::styled("Apply  ", base)];
            let mut btn_x = inner.x.saturating_add(7);
            for (i, (focus, label)) in labels.iter().enumerate() {
                let w = label.chars().count() as u16;
                let r = Rect {
                    x: btn_x,
                    y,
                    width: w,
                    height: 1,
                };
                self.hits.apply[i] = r;
                let style = if ready && self.focus == *focus {
                    theme.style(Role::Cursor)
                } else {
                    base
                };
                spans.push(Span::styled(format!("{label}  "), style));
                btn_x = btn_x.saturating_add(w).saturating_add(2);
            }
            // Trim the trailing gap from the last span's hit width only;
            // the rendered line keeps the two-space separation.
            f.render_widget(Paragraph::new(Line::from(spans)), row);
            y = y.saturating_add(1);
            if y < inner.bottom() {
                let note = if total == 0 {
                    "nothing to apply"
                } else if !overlaps.is_empty() {
                    "blocked until layout is valid"
                } else {
                    "L runtime · S config+reload · B both"
                };
                f.render_widget(
                    Paragraph::new(note).style(theme.style(Role::Muted)),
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

        if let Some((msg, kind)) = self.core.status() {
            let color = match kind {
                StatusKind::Success => theme.style(Role::Ok),
                StatusKind::Warning => theme.style(Role::Pending),
                StatusKind::Error => theme.style(Role::Error),
                StatusKind::Info => theme.style(Role::Muted),
            };
            let status_y = inner.bottom().saturating_sub(2).max(y.saturating_add(1));
            if status_y < inner.bottom() {
                let h = inner.bottom().saturating_sub(status_y);
                f.render_widget(
                    Paragraph::new(msg)
                        .style(color)
                        .wrap(ratatui::widgets::Wrap { trim: true }),
                    Rect {
                        x: inner.x,
                        y: status_y,
                        width: inner.width,
                        height: h,
                    },
                );
            }
        }
    }

    /// Mirror panel replaces Settings while picking a mirror target.
    fn draw_mirror_panel(&mut self, f: &mut Frame, area: Rect, theme: &Palette) {
        let Some(session) = self.interaction.mirror().cloned() else {
            return;
        };
        let block = theme.pane_block(
            " Mirror ",
            matches!(self.focus.pane(), super::focus::Pane::Settings),
        );
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(target) = self.core.outputs().get(session.target_idx) else {
            return;
        };
        let target_name = target.name.as_str().to_string();
        let plan = self.core.plan_mirror(&session.source, &target_name).ok();
        let (from, to) = match &plan {
            Some(p) => (
                format!("{}, {}", p.target_from.x, p.target_from.y),
                format!("{}, {}", p.target_to.x, p.target_to.y),
            ),
            None => ("-".into(), "-".into()),
        };
        let mut y = inner.y;
        let put = |f: &mut Frame, text: String, style: ratatui::style::Style, y: &mut u16| {
            if *y < inner.bottom() {
                let w = inner.width;
                f.render_widget(
                    Paragraph::new(text).style(style),
                    Rect {
                        x: inner.x,
                        y: *y,
                        width: w,
                        height: 1,
                    },
                );
                *y = y.saturating_add(1);
            }
        };
        let label = theme.style(Role::Body);
        let accent = theme.style(Role::Accent);
        put(
            f,
            format!("{:<11}{}", "Source", session.source),
            label,
            &mut y,
        );
        put(
            f,
            format!("{:<11}{}", "Target", target_name),
            accent,
            &mut y,
        );
        put(f, format!("{:<11}{from} → {to}", "Position"), label, &mut y);
        if y < inner.bottom() {
            y = y.saturating_add(1);
        }
        let muted = theme.style(Role::Muted);
        put(f, "Target keeps its own mode".into(), muted, &mut y);
        put(f, "Overlap check skipped (stacking)".into(), muted, &mut y);
        put(
            f,
            "niri may still reposition at runtime".into(),
            muted,
            &mut y,
        );
        if y < inner.bottom() {
            y = y.saturating_add(1);
        }
        self.hits.apply = [Rect::default(); 3];
        if y < inner.bottom() {
            let labels = [
                (Focus::ApplyLive, "[L] Live"),
                (Focus::ApplySave, "[S] Save"),
                (Focus::ApplyBoth, "[B] Both"),
            ];
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            };
            let mut spans = vec![Span::styled("Apply  ", accent)];
            let mut btn_x = inner.x.saturating_add(7);
            for (i, (focus, text)) in labels.iter().enumerate() {
                let w = text.chars().count() as u16;
                let r = Rect {
                    x: btn_x,
                    y,
                    width: w,
                    height: 1,
                };
                self.hits.apply[i] = r;
                let style = if self.focus == *focus {
                    theme.style(Role::Cursor)
                } else {
                    accent
                };
                spans.push(Span::styled(format!("{text}  "), style));
                btn_x = btn_x.saturating_add(w).saturating_add(2);
            }
            f.render_widget(Paragraph::new(Line::from(spans)), row);
            y = y.saturating_add(1);
        }
        put(f, "applies immediately · Esc cancels".into(), muted, &mut y);
        if let Some((msg, kind)) = self.core.status() {
            let color = match kind {
                StatusKind::Success => theme.style(Role::Ok),
                StatusKind::Warning => theme.style(Role::Pending),
                StatusKind::Error => theme.style(Role::Error),
                StatusKind::Info => theme.style(Role::Muted),
            };
            let status_y = inner.bottom().saturating_sub(2).max(y.saturating_add(1));
            if status_y < inner.bottom() {
                let h = inner.bottom().saturating_sub(status_y);
                f.render_widget(
                    Paragraph::new(msg)
                        .style(color)
                        .wrap(ratatui::widgets::Wrap { trim: true }),
                    Rect {
                        x: inner.x,
                        y: status_y,
                        width: inner.width,
                        height: h,
                    },
                );
            }
        }
    }

    pub(super) fn hit_settings_field(&self, col: u16, row: u16) -> Option<Focus> {
        self.hits
            .fields
            .iter()
            .find(|(_, r)| contains(*r, col, row))
            .map(|(f, _)| *f)
    }

    pub(super) fn hit_apply(&self, col: u16, row: u16) -> Option<ApplyMode> {
        if contains(self.hits.apply[0], col, row) {
            Some(ApplyMode::Live)
        } else if contains(self.hits.apply[1], col, row) {
            Some(ApplyMode::Persistent)
        } else if contains(self.hits.apply[2], col, row) {
            Some(ApplyMode::LiveAndPersistent)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::ConfigStore;
    use crate::core::Core;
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

    fn render_app(core: Core) -> String {
        let mut app =
            super::super::App::new(core, super::super::theme::Palette::new(true, true)).unwrap();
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
        text
    }

    fn seeded(tag: &str) -> Core {
        let backend =
            MockNiriBackend::new(vec![test_output("eDP-1", 0), test_output("HDMI-A-1", 1920)]);
        let dest =
            std::env::temp_dir().join(format!("nscr-tui-settings-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dest).unwrap();
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("simple");
        for entry in std::fs::read_dir(&src).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), dest.join(entry.file_name())).unwrap();
        }
        Core::load(Box::new(backend), ConfigStore::new(dest.join("config.kdl"))).unwrap()
    }

    #[test]
    fn dirty_field_renders_old_to_new_and_pending_list_groups_by_output() {
        let mut core = seeded("dirty");
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        // Park a second output's edit by selecting it, editing, returning.
        core.select_name("HDMI-A-1");
        core.draft_mut().unwrap().position = Position { x: 2000, y: 10 };
        core.recompute_dirty();
        core.select_name("eDP-1");
        let text = render_app(core);
        assert!(text.contains("~Scale      1.00 → 1.25"), "{text}");
        assert!(text.contains("~ scale"), "{text}");
        assert!(text.contains("1.00 → 1.25"), "{text}");
        assert!(text.contains("~ position"), "{text}");
        assert!(text.contains("[L] Live"), "{text}");
        assert!(
            text.contains("L runtime · S config+reload · B both"),
            "{text}"
        );
        assert!(!text.contains("No changes"), "{text}");
    }

    #[test]
    fn clean_state_apply_row_keeps_keys_and_says_nothing_to_apply() {
        let core = seeded("clean");
        let text = render_app(core);
        // Idle keeps the key labels visible (muted), with the reason below.
        assert!(
            text.contains("Apply  [L] Live  [S] Save  [B] Both"),
            "{text}"
        );
        assert!(text.contains("nothing to apply"), "{text}");
        // Clean state names the empty Pending section above the Apply row.
        assert!(text.contains("Pending"), "{text}");
        assert!(text.contains("  none · in sync with niri"), "{text}");
        let sync_y = text
            .lines()
            .position(|l| l.contains("none · in sync with niri"))
            .unwrap();
        let apply_y = text
            .lines()
            .position(|l| l.contains("Apply  [L] Live"))
            .unwrap();
        assert!(sync_y < apply_y, "sync line must sit above Apply:\n{text}");
        // No second separator: exactly one full-width solid rule line.
        let rule_line = format!("│{}│", "─".repeat(40));
        assert_eq!(
            text.matches(&rule_line).count(),
            1,
            "expected a single rule:\n{text}"
        );
        assert!(!text.contains("▸---"), "scale-bar marker leaked:\n{text}");
    }
}
