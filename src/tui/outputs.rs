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
            let mark = if output.enabled { "*" } else { "o" };
            let mut name = format!("{mark} {}", output.name);
            if is_focus {
                name.push_str("  focused");
            }
            let draft = if is_sel { self.core.draft() } else { None };
            let out_dirty = draft
                .map(|d| !pending_changes(output, d).is_empty())
                .unwrap_or(false);
            if out_dirty {
                name.push_str(" *");
            }
            let style = if is_sel {
                theme.selected
            } else if is_focus {
                theme.focused_output
            } else {
                ratatui::style::Style::default()
            };
            let row_h = if compact { 1 } else { 3 };
            let row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: row_h.min(inner.bottom().saturating_sub(y)),
            };
            self.hits.list_rows.push((idx, row));

            let prefix = if is_sel { ">" } else { " " };
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(format!("{prefix} ")),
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
                let mode = if is_sel {
                    self.core.draft().and_then(|d| d.mode).or(output.current)
                } else {
                    output.current
                };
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
                let scale = if is_sel {
                    self.core
                        .draft()
                        .map(|d| d.scale.0)
                        .unwrap_or(output.scale.0)
                } else {
                    output.scale.0
                };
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
