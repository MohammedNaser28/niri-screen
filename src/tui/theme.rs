use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy)]
pub struct Theme {
    pub selected: Style,
    pub focused_output: Style,
    pub muted: Style,
    pub success: Style,
    pub warning: Style,
    pub error: Style,
    pub accent: Style,
    pub header: Style,
    pub dirty: Style,
}

impl Theme {
    pub fn default_theme() -> Self {
        Self {
            // Selection is foreground-only (no background): it must read as
            // stronger text/border emphasis, never as a filled card.
            selected: Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            focused_output: Style::default().fg(Color::Cyan),
            muted: Style::default().fg(Color::DarkGray),
            success: Style::default().fg(Color::Green),
            warning: Style::default().fg(Color::Yellow),
            error: Style::default().fg(Color::Red),
            accent: Style::default().fg(Color::Cyan),
            header: Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            dirty: Style::default().fg(Color::Yellow),
        }
    }

    pub fn border(&self, active: bool) -> Style {
        if active {
            self.accent
        } else {
            Style::default()
        }
    }

    pub fn field(&self, active: bool) -> Style {
        if active {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }
    }

    /// Display-list row style. Geometry-neutral: selection/focus change only
    /// foreground and emphasis — never background, padding, indentation,
    /// row height, or borders. Selected + focused combines both semantics.
    pub fn output_style(&self, selected: bool, focused: bool) -> Style {
        match (selected, focused) {
            (true, true) => self.selected.add_modifier(Modifier::UNDERLINED),
            (true, false) => self.selected,
            (false, true) => self.focused_output,
            (false, false) => Style::default(),
        }
    }

    /// Canvas monitor style. Same selection semantics as the list; moving
    /// and hovered are transient interaction states layered on top.
    /// Never sets a background: monitors keep the canvas background and
    /// selection reads through the border + foreground only.
    pub fn canvas_style(
        &self,
        selected: bool,
        focused: bool,
        moving: bool,
        hovered: bool,
    ) -> Style {
        if moving {
            return self.warning.add_modifier(Modifier::BOLD);
        }
        if hovered && !selected {
            return self.field(true);
        }
        self.output_style(selected, focused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_style_distinguishes_states_by_style_only() {
        let theme = Theme::default_theme();
        let normal = theme.output_style(false, false);
        let selected = theme.output_style(true, false);
        let focused = theme.output_style(false, true);
        let both = theme.output_style(true, true);
        assert_ne!(selected, normal);
        assert_ne!(focused, normal);
        assert_ne!(both, selected);
        assert_eq!(normal, Style::default());
    }

    #[test]
    fn canvas_style_matches_list_selection_semantics() {
        let theme = Theme::default_theme();
        for (selected, focused) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(
                theme.canvas_style(selected, focused, false, false),
                theme.output_style(selected, focused),
                "selected={selected} focused={focused}"
            );
        }
        assert_ne!(
            theme.canvas_style(false, false, true, false),
            theme.output_style(false, false)
        );
    }

    #[test]
    fn selection_styles_never_fill_a_background() {
        // Monitors and rows must keep the canvas background; selection is
        // border/foreground emphasis only, never a filled card.
        let theme = Theme::default_theme();
        for (selected, focused) in [(false, false), (true, false), (false, true), (true, true)] {
            assert!(
                theme.output_style(selected, focused).bg.is_none(),
                "selected={selected} focused={focused}"
            );
            for (moving, hovered) in [(false, false), (true, false), (false, true)] {
                assert!(
                    theme
                        .canvas_style(selected, focused, moving, hovered)
                        .bg
                        .is_none(),
                    "selected={selected} focused={focused} moving={moving} hovered={hovered}"
                );
            }
        }
    }
}
