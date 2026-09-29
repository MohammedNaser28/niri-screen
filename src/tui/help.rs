use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

use super::theme::Theme;

pub fn help_lines() -> Vec<Line<'static>> {
    vec![
        Line::from("Navigation"),
        Line::from("  Up/Down  k/j     Select output / nudge"),
        Line::from("  Tab / BackTab    Next / previous field"),
        Line::from("  Left/Right h/l   Adjust value or position"),
        Line::from(""),
        Line::from("Editing"),
        Line::from("  Enter            Toggle / start text edit"),
        Line::from("  Shift+Arrows     Larger position step (10px)"),
        Line::from("  Drag             Move selected display"),
        Line::from(""),
        Line::from("Actions"),
        Line::from("  L                Apply live (runtime only)"),
        Line::from("  S                Save config and reload"),
        Line::from("  B                Live then save"),
        Line::from("  Ctrl+S           Save"),
        Line::from("  Ctrl+Shift+S     Live + save"),
        Line::from("  r                Refresh Niri state"),
        Line::from("  ?                This help"),
        Line::from("  q / Esc          Quit (confirms if dirty)"),
    ]
}

pub fn draw_help(f: &mut Frame, area: Rect, theme: &Theme) {
    let width = 52u16.min(area.width.saturating_sub(4)).max(20);
    let height = 22u16.min(area.height.saturating_sub(2)).max(8);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    let block = Block::default()
        .title(" Help ")
        .borders(Borders::ALL)
        .border_style(theme.accent);
    f.render_widget(
        Paragraph::new(help_lines())
            .block(block)
            .style(ratatui::style::Style::default()),
        rect,
    );
}

pub fn draw_quit(f: &mut Frame, area: Rect, theme: &Theme) {
    let width = 40u16.min(area.width.saturating_sub(4)).max(20);
    let height = 7u16.min(area.height.saturating_sub(2)).max(5);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    let text = vec![
        Line::from("Unsaved changes"),
        Line::from(""),
        Line::from("Quit without applying?"),
        Line::from("[Y] Yes    [N] No"),
    ];
    f.render_widget(
        Paragraph::new(text).block(
            Block::default()
                .title(" Quit ")
                .borders(Borders::ALL)
                .border_style(theme.warning),
        ),
        rect,
    );
}
