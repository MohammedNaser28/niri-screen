//! Tokenized theme: render code asks for a [`Role`], never for a `Color`.
//! This module is the only file that names a color (ANSI-16 by default,
//! opt-in truecolor via [`PaletteKind::Rgb`]).

use std::collections::HashMap;
use std::io::IsTerminal;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders};

/// Semantic style roles. Every role must stay distinguishable with color
/// disabled: every role except `Body` and `Ok` carries a modifier there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Body,
    Muted,
    Accent,
    Cursor,
    Pending,
    Ok,
    Error,
    Title,
}

/// Glyphs: one meaning each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// Cursor / focused row or field (gutter).
    Cursor,
    /// Output focused in niri.
    Focused,
    /// Disabled output.
    Disabled,
    /// Draft change pending.
    Dirty,
    /// Current refresh rate.
    CurrentRate,
    /// Overlap / error.
    Error,
    /// Mirror source/target.
    Mirror,
    /// Overlap hatch fill.
    Hatch,
}

pub const CURSOR: &str = "▸";
pub const FOCUSED: &str = "●";
pub const DISABLED: &str = "○";
pub const DIRTY: &str = "~";
pub const CURRENT_RATE: &str = "✓";
pub const ERROR: &str = "!";
pub const MIRROR: &str = "⧉";
pub const HATCH: &str = "░";

impl Glyph {
    pub fn unicode(self) -> &'static str {
        match self {
            Glyph::Cursor => CURSOR,
            Glyph::Focused => FOCUSED,
            Glyph::Disabled => DISABLED,
            Glyph::Dirty => DIRTY,
            Glyph::CurrentRate => CURRENT_RATE,
            Glyph::Error => ERROR,
            Glyph::Mirror => MIRROR,
            Glyph::Hatch => HATCH,
        }
    }

    pub fn ascii(self) -> &'static str {
        match self {
            Glyph::Cursor => ">",
            Glyph::Focused => "*",
            Glyph::Disabled => "o",
            Glyph::Dirty => "~",
            Glyph::CurrentRate => "+",
            Glyph::Error => "!",
            Glyph::Mirror => "=",
            Glyph::Hatch => "#",
        }
    }
}

/// Which fixed palette hue roles resolve to. `Rgb` (the default) is the
/// fixed truecolor palette — identical on every terminal. `Ansi` is
/// ANSI-16, whose rendering depends on the terminal theme.
/// Resolution: `--palette` flag > `NDM_PALETTE` > `Rgb`, with `Rgb`
/// falling back to `Ansi` unless `COLORTERM` advertises
/// truecolor/24bit. Color-off rules always win over the palette (the
/// no-color branch of [`Palette::style`] never consults `kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum PaletteKind {
    Ansi,
    #[default]
    Rgb,
}

impl PaletteKind {
    /// Parse an `NDM_PALETTE`-style value (`ansi`/`rgb`, case-insensitive).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ansi" => Some(Self::Ansi),
            "rgb" => Some(Self::Rgb),
            _ => None,
        }
    }

    fn resolve(env: &HashMap<String, String>, flag: Option<PaletteKind>) -> Self {
        let want = flag
            .or_else(|| env.get("NDM_PALETTE").and_then(|v| Self::parse(v)))
            .unwrap_or_default();
        if want == Self::Rgb && !Self::truecolor(env) {
            Self::Ansi
        } else {
            want
        }
    }

    fn truecolor(env: &HashMap<String, String>) -> bool {
        env.get("COLORTERM").is_some_and(|v| {
            let v = v.to_ascii_lowercase();
            v.contains("truecolor") || v.contains("24bit")
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub color: bool,
    pub unicode: bool,
    pub kind: PaletteKind,
}

/// When to emit ANSI color. Resolution order (highest first):
/// `--color` flag, then `NDM_COLOR`, then the `NO_COLOR` / `TERM=dumb`
/// vetoes, then whether stdout is a TTY.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ColorChoice {
    Always,
    Auto,
    Never,
}

impl ColorChoice {
    /// Parse an `NDM_COLOR`-style value (`always`/`auto`/`never`, case-insensitive).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "always" => Some(Self::Always),
            "auto" => Some(Self::Auto),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    /// Whether this choice came out as unconditional `always` (flag wins
    /// over `NDM_COLOR` when it is `Always` or `Never`; `Auto` falls through).
    pub fn is_always(self, env: &HashMap<String, String>) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => env
                .get("NDM_COLOR")
                .and_then(|v| Self::parse(v))
                == Some(Self::Always),
        }
    }
}

impl Palette {
    /// Direct construction (tests, startup): no env reads. Default palette.
    pub const fn new(color: bool, unicode: bool) -> Self {
        Self {
            color,
            unicode,
            kind: PaletteKind::Ansi,
        }
    }

    /// Detect from the process environment and stdout TTY-ness, no flags.
    pub fn detect() -> Self {
        Self::detect_with(None, None)
    }

    /// Detect with optional `--color` / `--palette` flag choices.
    /// Color precedence: flag > `NDM_COLOR` > `NO_COLOR` (non-empty) > `TERM=dumb` > TTY.
    /// Palette precedence: flag > `NDM_PALETTE` > rgb (ansi without truecolor).
    /// Unicode glyphs fall back to ASCII on dumb terminals and non-UTF-8 locales.
    pub fn detect_with(choice: Option<ColorChoice>, palette: Option<PaletteKind>) -> Self {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::detect_from(&env, std::io::stdout().is_terminal(), choice, palette)
    }

    /// [`Palette::detect_with`] over an injected env map (unit tests).
    pub fn detect_from(
        env: &HashMap<String, String>,
        stdout_is_tty: bool,
        choice: Option<ColorChoice>,
        palette: Option<PaletteKind>,
    ) -> Self {
        let term_dumb = env.get("TERM").is_some_and(|t| t == "dumb");
        let utf8_locale = ["LC_ALL", "LANG"].iter().any(|k| {
            env.get(*k).is_some_and(|v| {
                let v = v.to_ascii_lowercase();
                v.contains("utf-8") || v.contains("utf8")
            })
        });
        Self {
            color: Self::resolve_color(env, stdout_is_tty, choice),
            unicode: !term_dumb && utf8_locale,
            kind: PaletteKind::resolve(env, palette),
        }
    }

    fn resolve_color(
        env: &HashMap<String, String>,
        stdout_is_tty: bool,
        choice: Option<ColorChoice>,
    ) -> bool {
        // Flag (when decisive) > NDM_COLOR (when decisive) > vetoes > TTY.
        match choice {
            Some(ColorChoice::Always) => return true,
            Some(ColorChoice::Never) => return false,
            _ => {}
        }
        match env.get("NDM_COLOR").and_then(|v| ColorChoice::parse(v)) {
            Some(ColorChoice::Always) => return true,
            Some(ColorChoice::Never) => return false,
            _ => {}
        }
        if env.get("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return false;
        }
        if env.get("TERM").is_some_and(|t| t == "dumb") {
            return false;
        }
        stdout_is_tty
    }

    pub fn glyph(&self, glyph: Glyph) -> &'static str {
        if self.unicode {
            glyph.unicode()
        } else {
            glyph.ascii()
        }
    }

    pub fn style(&self, role: Role) -> Style {
        if self.color {
            use Color::{Cyan, DarkGray, Green, Red, Rgb, Yellow};
            let fg = match (self.kind, role) {
                (_, Role::Body | Role::Title) => None,
                (PaletteKind::Ansi, Role::Muted) => Some(DarkGray),
                (PaletteKind::Ansi, Role::Accent | Role::Cursor) => Some(Cyan),
                (PaletteKind::Ansi, Role::Pending) => Some(Yellow),
                (PaletteKind::Ansi, Role::Ok) => Some(Green),
                (PaletteKind::Ansi, Role::Error) => Some(Red),
                (PaletteKind::Rgb, Role::Muted) => Some(Rgb(138, 155, 159)),
                (PaletteKind::Rgb, Role::Accent | Role::Cursor) => Some(Rgb(95, 208, 224)),
                (PaletteKind::Rgb, Role::Pending) => Some(Rgb(232, 196, 106)),
                (PaletteKind::Rgb, Role::Ok) => Some(Rgb(134, 212, 147)),
                (PaletteKind::Rgb, Role::Error) => Some(Rgb(242, 122, 130)),
            };
            let mut style = Style::default();
            if let Some(c) = fg {
                style = style.fg(c);
            }
            if matches!(role, Role::Accent | Role::Cursor | Role::Error) {
                style = style.add_modifier(Modifier::BOLD);
            }
            if matches!(role, Role::Title) {
                style = style.add_modifier(Modifier::REVERSED | Modifier::BOLD);
            }
            style
        } else {
            match role {
                Role::Body | Role::Ok => Style::default(),
                Role::Muted => Style::default().add_modifier(Modifier::DIM),
                Role::Accent => Style::default().add_modifier(Modifier::BOLD),
                Role::Cursor => {
                    Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                }
                Role::Pending => Style::default().add_modifier(Modifier::BOLD),
                Role::Error => Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED),
                Role::Title => Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED),
            }
        }
    }

    /// Pane border: Accent when the pane is focused, Muted otherwise.
    /// Foreground-only: selection never fills a background.
    /// Pane block: the focused pane gets a Double border with Accent
    /// border and title; other panes get plain borders in Muted.
    pub fn pane_block(&self, title: impl Into<Line<'static>>, focused: bool) -> Block<'static> {
        let (border_type, border_style, title_style) = if focused {
            (
                BorderType::Double,
                self.style(Role::Accent),
                self.style(Role::Accent),
            )
        } else {
            (
                BorderType::Plain,
                self.style(Role::Muted),
                self.style(Role::Muted),
            )
        };
        Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_type(border_type)
            .border_style(border_style)
            .title_style(title_style)
    }

    /// Display-list row style. Geometry-neutral: selection/focus change only
    /// foreground and emphasis — never background, padding, indentation,
    /// row height, or borders. Selected + focused combines both semantics.
    pub fn output_style(&self, selected: bool, focused: bool) -> Style {
        match (selected, focused) {
            (true, true) => self.style(Role::Cursor).add_modifier(Modifier::UNDERLINED),
            (true, false) => self.style(Role::Cursor),
            (false, true) => self.style(Role::Accent),
            (false, false) => self.style(Role::Body),
        }
    }

    /// Canvas monitor style. Selected monitors use Accent (drawn with a
    /// double border); other monitors are Muted plain, with the
    /// niri-focused one distinguished by its `●` label glyph, not color.
    /// Moving is Pending bold; hovered is Cursor. Never sets a background.
    pub fn canvas_style(
        &self,
        selected: bool,
        focused: bool,
        moving: bool,
        hovered: bool,
    ) -> Style {
        if moving {
            return self.style(Role::Pending).add_modifier(Modifier::BOLD);
        }
        if hovered && !selected {
            return self.style(Role::Cursor);
        }
        if selected && focused {
            return self.style(Role::Accent).add_modifier(Modifier::UNDERLINED);
        }
        if selected {
            return self.style(Role::Accent);
        }
        self.style(Role::Muted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ROLES: [Role; 8] = [
        Role::Body,
        Role::Muted,
        Role::Accent,
        Role::Cursor,
        Role::Pending,
        Role::Ok,
        Role::Error,
        Role::Title,
    ];

    const ALL_GLYPHS: [Glyph; 8] = [
        Glyph::Cursor,
        Glyph::Focused,
        Glyph::Disabled,
        Glyph::Dirty,
        Glyph::CurrentRate,
        Glyph::Error,
        Glyph::Mirror,
        Glyph::Hatch,
    ];

    #[test]
    fn no_color_emits_no_color_and_nontrivial_roles_carry_modifiers() {
        let p = Palette {
            color: false,
            unicode: true,
            kind: PaletteKind::Ansi,
        };
        for role in ALL_ROLES {
            let style = p.style(role);
            assert!(style.fg.is_none(), "{role:?} emitted fg {style:?}");
            assert!(style.bg.is_none(), "{role:?} emitted bg {style:?}");
            if !matches!(role, Role::Body | Role::Ok) {
                assert_ne!(
                    style.add_modifier,
                    Modifier::empty(),
                    "{role:?} has no modifier without color"
                );
            }
        }
    }

    #[test]
    fn color_roles_use_ansi16_and_no_backgrounds() {
        let p = Palette {
            color: true,
            unicode: true,
            kind: PaletteKind::Ansi,
        };
        assert_eq!(p.style(Role::Muted).fg, Some(Color::DarkGray));
        assert_eq!(p.style(Role::Accent).fg, Some(Color::Cyan));
        assert!(p.style(Role::Accent).add_modifier.contains(Modifier::BOLD));
        assert_eq!(p.style(Role::Cursor).fg, Some(Color::Cyan));
        assert_eq!(p.style(Role::Pending).fg, Some(Color::Yellow));
        assert_eq!(p.style(Role::Ok).fg, Some(Color::Green));
        assert_eq!(p.style(Role::Error).fg, Some(Color::Red));
        assert!(p.style(Role::Error).add_modifier.contains(Modifier::BOLD));
        assert!(p
            .style(Role::Title)
            .add_modifier
            .contains(Modifier::REVERSED | Modifier::BOLD));
        for role in ALL_ROLES {
            assert!(p.style(role).bg.is_none(), "{role:?} has a background");
        }
    }

    #[test]
    fn each_glyph_has_exactly_one_meaning() {
        let unicode: Vec<_> = ALL_GLYPHS.iter().map(|g| g.unicode()).collect();
        let ascii: Vec<_> = ALL_GLYPHS.iter().map(|g| g.ascii()).collect();
        for (i, a) in unicode.iter().enumerate() {
            for b in unicode.iter().skip(i + 1) {
                assert_ne!(a, b, "unicode glyphs collide: {unicode:?}");
            }
        }
        for (i, a) in ascii.iter().enumerate() {
            for b in ascii.iter().skip(i + 1) {
                assert_ne!(a, b, "ascii glyphs collide: {ascii:?}");
            }
        }
        assert_eq!(unicode, vec!["▸", "●", "○", "~", "✓", "!", "⧉", "░"]);
        assert_eq!(ascii, vec![">", "*", "o", "~", "+", "!", "=", "#"]);
        let uni = Palette {
            color: true,
            unicode: true,
            kind: PaletteKind::Ansi,
        };
        let asc = Palette {
            color: true,
            unicode: false,
            kind: PaletteKind::Ansi,
        };
        for g in ALL_GLYPHS {
            assert_eq!(uni.glyph(g), g.unicode());
            assert_eq!(asc.glyph(g), g.ascii());
        }
    }

    #[test]
    fn output_style_distinguishes_states_by_style_only() {
        let theme = Palette {
            color: true,
            unicode: true,
            kind: PaletteKind::Ansi,
        };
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
    fn canvas_style_selected_is_accent_others_muted() {
        let theme = Palette {
            color: true,
            unicode: true,
            kind: PaletteKind::Ansi,
        };
        assert_eq!(
            theme.canvas_style(true, false, false, false),
            theme.style(Role::Accent)
        );
        assert_eq!(
            theme.canvas_style(false, false, false, false),
            theme.style(Role::Muted)
        );
        assert_eq!(
            theme.canvas_style(false, true, false, false),
            theme.style(Role::Muted),
            "niri-focused is marked by the label glyph, not the border"
        );
        assert_ne!(
            theme.canvas_style(true, true, false, false),
            theme.canvas_style(true, false, false, false)
        );
        assert_eq!(
            theme.canvas_style(false, false, true, false),
            theme.style(Role::Pending).add_modifier(Modifier::BOLD)
        );
        assert_eq!(
            theme.canvas_style(false, false, false, true),
            theme.style(Role::Cursor)
        );
    }

    #[test]
    fn selection_styles_never_fill_a_background() {
        let theme = Palette {
            color: true,
            unicode: true,
            kind: PaletteKind::Ansi,
        };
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

    fn env(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn detect_from_injected_env() {
        // TERM variants on a TTY.
        assert!(Palette::detect_from(&env(&[("TERM", "alacritty")]), true, None, None).color);
        assert!(Palette::detect_from(&env(&[("TERM", "xterm-256color")]), true, None, None).color);
        assert!(!Palette::detect_from(&env(&[("TERM", "dumb")]), true, None, None).color);
        // NO_COLOR: empty allows color, non-empty vetoes it.
        assert!(Palette::detect_from(&env(&[("TERM", "alacritty"), ("NO_COLOR", "")]), true, None, None).color);
        assert!(!Palette::detect_from(&env(&[("TERM", "alacritty"), ("NO_COLOR", "1")]), true, None, None).color);
        // No TTY: no color unless forced.
        assert!(!Palette::detect_from(&env(&[("TERM", "alacritty")]), false, None, None).color);
    }

    #[test]
    fn detect_precedence_flag_beats_ndm_color_beats_vetoes() {
        let vetoed = env(&[("TERM", "alacritty"), ("NO_COLOR", "1")]);
        assert!(Palette::detect_from(&vetoed, true, Some(ColorChoice::Always), None).color);
        assert!(!Palette::detect_from(&env(&[("TERM", "alacritty")]), true, Some(ColorChoice::Never), None).color);
        // NDM_COLOR beats the vetoes but loses to the flag.
        let ndm_always = env(&[("TERM", "dumb"), ("NDM_COLOR", "always")]);
        assert!(Palette::detect_from(&ndm_always, false, None, None).color);
        assert!(!Palette::detect_from(&ndm_always, true, Some(ColorChoice::Never), None).color);
        let ndm_never = env(&[("TERM", "alacritty"), ("NDM_COLOR", "never")]);
        assert!(!Palette::detect_from(&ndm_never, true, None, None).color);
        assert!(Palette::detect_from(&ndm_never, true, Some(ColorChoice::Always), None).color);
        // Auto flag falls through to env resolution.
        assert!(!Palette::detect_from(&vetoed, true, Some(ColorChoice::Auto), None).color);
        assert!(ColorChoice::Always.is_always(&vetoed));
        assert!(ColorChoice::Auto.is_always(&ndm_always));
        assert!(!ColorChoice::Never.is_always(&ndm_always));
    }

    const HUE_ROLES: [Role; 5] = [
        Role::Accent,
        Role::Pending,
        Role::Ok,
        Role::Error,
        Role::Muted,
    ];

    #[test]
    fn hue_roles_pairwise_distinct_in_both_palettes() {
        for kind in [PaletteKind::Ansi, PaletteKind::Rgb] {
            let p = Palette {
                color: true,
                unicode: true,
                kind,
            };
            let fgs: Vec<Option<Color>> = HUE_ROLES.iter().map(|r| p.style(*r).fg).collect();
            for (i, a) in fgs.iter().enumerate() {
                assert!(a.is_some(), "{kind:?} {:?} has no fg", HUE_ROLES[i]);
                for b in fgs.iter().skip(i + 1) {
                    assert_ne!(a, b, "{kind:?} hue roles collide: {fgs:?}");
                }
            }
        }
    }

    #[test]
    fn rgb_palette_emits_truecolor_values() {
        let p = Palette {
            color: true,
            unicode: true,
            kind: PaletteKind::Rgb,
        };
        assert_eq!(p.style(Role::Accent).fg, Some(Color::Rgb(95, 208, 224)));
        assert!(p.style(Role::Accent).add_modifier.contains(Modifier::BOLD));
        assert_eq!(p.style(Role::Cursor).fg, Some(Color::Rgb(95, 208, 224)));
        assert!(p.style(Role::Cursor).add_modifier.contains(Modifier::BOLD));
        assert_eq!(p.style(Role::Pending).fg, Some(Color::Rgb(232, 196, 106)));
        assert_eq!(p.style(Role::Ok).fg, Some(Color::Rgb(134, 212, 147)));
        assert_eq!(p.style(Role::Error).fg, Some(Color::Rgb(242, 122, 130)));
        assert!(p.style(Role::Error).add_modifier.contains(Modifier::BOLD));
        assert_eq!(p.style(Role::Muted).fg, Some(Color::Rgb(138, 155, 159)));
        // Body / Title unchanged across palettes.
        let a = Palette::new(true, true);
        assert_eq!(p.style(Role::Body), a.style(Role::Body));
        assert_eq!(p.style(Role::Title), a.style(Role::Title));
        for role in ALL_ROLES {
            assert!(p.style(role).bg.is_none(), "{role:?} has a background");
        }
    }

    #[test]
    fn rgb_without_truecolor_falls_back_to_ansi() {
        let ansi = Palette::new(true, true);
        for extra in [
            vec![],
            vec![("COLORTERM", "")],
            vec![("COLORTERM", "yes")],
            vec![("COLORTERM", "256")],
        ] {
            let mut pairs = vec![("TERM", "alacritty")];
            pairs.extend(extra);
            let p = Palette::detect_from(&env(&pairs), true, None, Some(PaletteKind::Rgb));
            assert_eq!(p.kind, PaletteKind::Ansi, "{pairs:?}");
            assert!(p.color, "{pairs:?}");
            for role in ALL_ROLES {
                assert_eq!(p.style(role), ansi.style(role), "{pairs:?} {role:?}");
            }
        }
        // Env-requested rgb also falls back without truecolor.
        let p = Palette::detect_from(
            &env(&[("TERM", "alacritty"), ("NDM_PALETTE", "rgb")]),
            true,
            None,
            None,
        );
        assert_eq!(p.kind, PaletteKind::Ansi);
    }

    #[test]
    fn palette_kind_precedence_table() {
        let tc = |extra: &[(&str, &str)]| {
            let mut pairs = vec![("TERM", "alacritty"), ("COLORTERM", "truecolor")];
            pairs.extend_from_slice(extra);
            env(&pairs)
        };
        let kind = |e: &std::collections::HashMap<String, String>, flag: Option<PaletteKind>| {
            Palette::detect_from(e, true, None, flag).kind
        };
        // Default is the fixed rgb palette (truecolor present here);
        // without COLORTERM=truecolor/24bit the default falls back to ansi.
        assert_eq!(kind(&tc(&[]), None), PaletteKind::Rgb);
        assert_eq!(
            kind(&env(&[("TERM", "alacritty")]), None),
            PaletteKind::Ansi
        );
        // Env beats default in both directions.
        assert_eq!(kind(&tc(&[("NDM_PALETTE", "rgb")]), None), PaletteKind::Rgb);
        assert_eq!(kind(&tc(&[("NDM_PALETTE", "ansi")]), None), PaletteKind::Ansi);
        // Flag beats env, both directions.
        assert_eq!(
            kind(&tc(&[("NDM_PALETTE", "ansi")]), Some(PaletteKind::Rgb)),
            PaletteKind::Rgb
        );
        assert_eq!(
            kind(&tc(&[("NDM_PALETTE", "rgb")]), Some(PaletteKind::Ansi)),
            PaletteKind::Ansi
        );
        assert_eq!(kind(&tc(&[]), Some(PaletteKind::Rgb)), PaletteKind::Rgb);
        // 24bit spelling counts as truecolor; unknown values fall through.
        let e24 = env(&[("TERM", "alacritty"), ("COLORTERM", "24bit")]);
        assert_eq!(kind(&e24, Some(PaletteKind::Rgb)), PaletteKind::Rgb);
        assert_eq!(
            kind(&tc(&[("NDM_PALETTE", "bogus")]), None),
            PaletteKind::Rgb
        );
        // Color-off rules still win over palette: no fg is emitted.
        for color_off in [
            tc(&[("NO_COLOR", "1")]),
            env(&[("TERM", "dumb"), ("COLORTERM", "truecolor")]),
        ] {
            let p = Palette::detect_from(&color_off, true, None, Some(PaletteKind::Rgb));
            assert!(!p.color, "{color_off:?}");
            for role in ALL_ROLES {
                assert!(p.style(role).fg.is_none(), "{role:?} emitted fg: {color_off:?}");
            }
        }
        let never = Palette::detect_from(
            &tc(&[]),
            true,
            Some(ColorChoice::Never),
            Some(PaletteKind::Rgb),
        );
        assert!(!never.color);
        assert!(never.style(Role::Accent).fg.is_none());
    }
}
