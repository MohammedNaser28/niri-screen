use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use super::focus::Focus;
use super::layout::contains;
use super::theme::Theme;
use super::App;
use crate::core::{ApplyMode, StatusKind};
use crate::domain::{pending_changes, unique_resolutions};

impl App {
    pub(super) fn draw_settings(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if area.width < 8 || area.height < 4 {
            return;
        }
        let name = self.core.selected_name().unwrap_or("?");
        let dirty_mark = if self.core.is_dirty() { "  *" } else { "" };
        let title = format!(" {name}{dirty_mark} ");
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border(matches!(
                self.focus,
                Focus::Resolution
                    | Focus::Refresh
                    | Focus::Scale
                    | Focus::Position
                    | Focus::Transform
                    | Focus::Enable
                    | Focus::ApplyLive
                    | Focus::ApplySave
                    | Focus::ApplyBoth
            )));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let Some(draft) = self.core.draft() else {
            return;
        };
        let Some(output) = self.core.selected() else {
            return;
        };
        let pending = pending_changes(output, draft);
        let mode = draft.mode.or(output.current);
        let res = mode
            .map(|m| format!("{} x {}", m.width, m.height))
            .unwrap_or_else(|| "n/a".into());
        let refresh = mode
            .map(|m| {
                let mut s = m.refresh.format_hz_compact();
                if m.preferred {
                    s.push_str("  *");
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

        let mut rows: Vec<(Focus, String)> = vec![
            (Focus::Resolution, format!("Resolution   {res}")),
            (Focus::Refresh, format!("Refresh      {refresh}")),
            (Focus::Scale, format!("Scale        {scale_text}")),
            (Focus::Position, format!("Position     {pos_text}")),
            (
                Focus::Transform,
                format!("Transform    {}", draft.transform.display()),
            ),
            (Focus::Enable, format!("Enabled      {enabled}")),
        ];

        let nres = unique_resolutions(&output.modes).len();
        if let Some((_, s)) = rows.iter_mut().find(|(f, _)| *f == Focus::Resolution) {
            if nres > 1 {
                s.push_str("   < >");
            }
        }

        let mut y = inner.y;
        self.hits.fields.clear();
        for (focus, text) in &rows {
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
            // Fixed-width keyboard-focus gutter: always 2 cells, so the
            // focused row never shifts geometry. Visible with or without
            // color support; the color highlight is applied on top.
            f.render_widget(
                Paragraph::new(format!("{}{text}", focus_gutter(self.focus == *focus)))
                    .style(theme.field(self.focus == *focus)),
                row,
            );
            y = y.saturating_add(1);
        }

        // Scale bar (compact).
        if y < inner.bottom() {
            let bar = scale_bar(draft.scale.0, inner.width);
            f.render_widget(
                Paragraph::new(bar).style(theme.muted),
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
            y = y.saturating_add(1);
        }

        let pending_title = if pending.is_empty() {
            "No changes".to_string()
        } else {
            format!("{} change(s) pending", pending.len())
        };
        if y < inner.bottom() {
            let st = if pending.is_empty() {
                theme.muted
            } else {
                theme.dirty
            };
            f.render_widget(
                Paragraph::new(pending_title).style(st),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
        }
        for ch in pending.iter().take(4) {
            if y >= inner.bottom() {
                break;
            }
            f.render_widget(
                Paragraph::new(format!("  {}", ch.line())).style(theme.muted),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
        }

        // Draft-layout overlap warning: Niri would silently reposition
        // overlapping outputs, so the problem is shown while editing and
        // Apply refuses it. Restrained to two lines; Apply reports the rest.
        for ov in self.core.layout_overlaps().iter().take(2) {
            if y >= inner.bottom() {
                break;
            }
            f.render_widget(
                Paragraph::new(format!(
                    "! Overlap: {} overlaps {} by {}x{}px",
                    ov.first, ov.second, ov.overlap.x_overlap, ov.overlap.y_overlap,
                ))
                .style(theme.warning),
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
            y = y.saturating_add(1);
        }
        if y < inner.bottom() {
            let total = self.core.pending_change_count();
            let label = if total == 0 {
                "Apply  No changes".to_string()
            } else {
                format!("Apply ({total} pending)")
            };
            f.render_widget(
                Paragraph::new(label).style(theme.muted),
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
            );
            y = y.saturating_add(1);
        }

        let labels = [
            (Focus::ApplyLive, "[L] Live"),
            (Focus::ApplySave, "[S] Save"),
            (Focus::ApplyBoth, "[B] Both"),
        ];
        let btn_w = 12u16.min(inner.width / 3).max(8);
        self.hits.apply = [Rect::default(); 3];
        if y < inner.bottom() {
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            };
            let chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(btn_w),
                    Constraint::Length(btn_w),
                    Constraint::Length(btn_w),
                    Constraint::Min(0),
                ])
                .split(row);
            for (i, (focus, label)) in labels.iter().enumerate() {
                let r = chunks.get(i).copied().unwrap_or(Rect::default());
                self.hits.apply[i] = r;
                let mut style = theme.field(self.focus == *focus);
                if *focus == Focus::ApplySave && self.core.is_dirty() && self.focus != *focus {
                    style = theme.dirty;
                }
                f.render_widget(Paragraph::new(*label).style(style), r);
            }
        }

        if let Some((msg, kind)) = self.core.status() {
            let color = match kind {
                StatusKind::Success => theme.success,
                StatusKind::Warning => theme.warning,
                StatusKind::Error => theme.error,
                StatusKind::Info => theme.muted,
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

fn scale_bar(value: f64, width: u16) -> String {
    let w = width.saturating_sub(1) as usize;
    if w < 8 {
        return String::new();
    }
    let min = 0.5_f64;
    let max = 2.0_f64;
    let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let pos = ((w - 1) as f64 * t).round() as usize;
    let mut s = String::from("  ");
    for i in 0..w.saturating_sub(2) {
        if i == pos {
            s.push('*');
        } else {
            s.push('-');
        }
    }
    s
}

/// Fixed-width keyboard-focus gutter for settings rows. Always exactly 2
/// cells (`"> "` focused, `"  "` otherwise) so focus never shifts layout
/// geometry. Text-based, so it works with or without color support.
pub(super) fn focus_gutter(focused: bool) -> &'static str {
    if focused {
        "> "
    } else {
        "  "
    }
}

#[cfg(test)]
mod tests {
    use super::{focus_gutter, scale_bar};

    #[test]
    fn scale_bar_marks_midpoint() {
        let s = scale_bar(1.25, 24);
        assert!(s.contains('*'));
        assert!(s.contains('-'));
    }

    #[test]
    fn focus_gutter_is_fixed_width() {
        assert_eq!(focus_gutter(true), "> ");
        assert_eq!(focus_gutter(false), "  ");
        assert_eq!(focus_gutter(true).len(), focus_gutter(false).len());
    }
}
