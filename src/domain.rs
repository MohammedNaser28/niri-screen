//! Application domain model: outputs, modes, geometry, and validation.
//!
//! This layer is deliberately dependency-free: no `ratatui`, no
//! `std::process::Command`, no config-file knowledge. It owns:
//!
//! * [`Transform`]: the single source of truth for output rotation,
//!   moved here from the old `types` module (same type, new home).
//! * [`Mode`]: a display mode by value. Refresh rates stay in integer
//!   milli-Hz ([`MilliHz`]) so comparison and serialization are exact.
//! * [`Output`]: observed output state. [`OutputUpdate`] is the separate
//!   patch type for *requested* changes (see below).
//! * [`sort_outputs`]: the one deterministic ordering policy.
//! * [`logical_dimensions`]: the one geometry calculation (rotation-aware).
//! * [`ValidationError`] + validators: the one reusable validation layer.
//!
//! `Output` is observed state; `OutputUpdate` is a requested change. The
//! application core resolves a patch against current state before persisting.

use anyhow::Result;
use thiserror::Error;

/// Refresh rate in integer milli-Hz, e.g. `143981` for 143.981 Hz.
///
/// Niri reports refresh rates this way in JSON; keeping the integer form
/// avoids floating-point equality problems in mode comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MilliHz(pub u32);

impl MilliHz {
    pub fn as_hz(self) -> f64 {
        f64::from(self.0) / 1000.0
    }

    /// Human-readable form, e.g. `"143.981 Hz"`.
    pub fn format_hz(self) -> String {
        format!("{:.3} Hz", self.as_hz())
    }

    /// Compact label: `"144 Hz"` when whole, otherwise `"143.981 Hz"`.
    pub fn format_hz_compact(self) -> String {
        if self.0.is_multiple_of(1000) {
            format!("{} Hz", self.0 / 1000)
        } else {
            self.format_hz()
        }
    }
}

/// Output scale factor, e.g. `1.25`.
///
/// The inner value is public for cheap construction from trusted (IPC)
/// sources; user-supplied values must go through [`validate_scale`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale(pub f64);

/// Position in the global compositing coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

/// Strongly-typed output name (connector or descriptive name).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutputName(pub String);

impl OutputName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for OutputName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for OutputName {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&str> for OutputName {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

/// A display mode, compared by value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh: MilliHz,
    pub preferred: bool,
}

impl Mode {
    /// Short label for UI lists, e.g. `"2560x1440@143.981Hz"`.
    pub fn display_label(self) -> String {
        format!(
            "{}x{}@{:.3}Hz",
            self.width,
            self.height,
            self.refresh.as_hz()
        )
    }

    /// Exact Niri mode selector for config files and live commands,
    /// e.g. `"2560x1440@143.981"`. The refresh rate must match what Niri
    /// reports to three decimals.
    pub fn config_string(self) -> String {
        format!("{}x{}@{:.3}", self.width, self.height, self.refresh.as_hz())
    }
}

/// Observed output state.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub name: OutputName,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    /// Current mode. `None` when disabled or when Niri reports an
    /// out-of-range mode index.
    pub current: Option<Mode>,
    pub position: Position,
    pub scale: Scale,
    pub transform: Transform,
    pub make: Option<String>,
    pub model: Option<String>,
}

/// Requested output changes. Every field is optional: `None` means "leave
/// the current value alone". The core resolves a patch against the observed
/// [`Output`] before persisting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputUpdate {
    pub mode: Option<Mode>,
    pub scale: Option<Scale>,
    pub position: Option<Position>,
    pub transform: Option<Transform>,
    pub enabled: Option<bool>,
}

impl OutputUpdate {
    pub fn is_empty(&self) -> bool {
        self.mode.is_none()
            && self.scale.is_none()
            && self.position.is_none()
            && self.transform.is_none()
            && self.enabled.is_none()
    }

    /// Number of requested fields in this patch.
    pub fn field_count(&self) -> usize {
        usize::from(self.mode.is_some())
            + usize::from(self.scale.is_some())
            + usize::from(self.position.is_some())
            + usize::from(self.transform.is_some())
            + usize::from(self.enabled.is_some())
    }
}

/// One human-readable pending change, derived from a sparse update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChange {
    pub field: &'static str,
    pub from: String,
    pub to: String,
}

impl PendingChange {
    pub fn line(&self) -> String {
        format!("{}  {} -> {}", self.field, self.from, self.to)
    }
}

/// Unique (width, height) pairs, largest first. Duplicate refresh rates collapse.
pub fn unique_resolutions(modes: &[Mode]) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = Vec::new();
    for m in modes {
        let pair = (m.width, m.height);
        if !v.contains(&pair) {
            v.push(pair);
        }
    }
    v.sort_by_key(|(w, h)| std::cmp::Reverse(*w * *h));
    v
}

/// Modes matching a resolution, highest refresh first.
pub fn modes_for_resolution(modes: &[Mode], width: u32, height: u32) -> Vec<Mode> {
    let mut v: Vec<Mode> = modes
        .iter()
        .copied()
        .filter(|m| m.width == width && m.height == height)
        .collect();
    v.sort_by_key(|m| std::cmp::Reverse(m.refresh));
    v
}

/// Pick a mode for `width`x`height`, preferring `prefer` refresh, then the
/// preferred flag, then the highest refresh.
pub fn select_mode(
    modes: &[Mode],
    width: u32,
    height: u32,
    prefer: Option<MilliHz>,
) -> Option<Mode> {
    let cand = modes_for_resolution(modes, width, height);
    if let Some(r) = prefer {
        if let Some(m) = cand.iter().find(|m| m.refresh == r) {
            return Some(*m);
        }
    }
    cand.iter()
        .find(|m| m.preferred)
        .copied()
        .or_else(|| cand.first().copied())
}

/// Compact pending-change list from observed state vs a draft.
pub fn pending_changes(output: &Output, draft: &OutputSettings) -> Vec<PendingChange> {
    let u = draft.diff_from_observed(output);
    let mut out = Vec::new();
    if let Some(mode) = u.mode {
        let old = output.current;
        if old.map(|m| (m.width, m.height)) != Some((mode.width, mode.height)) {
            out.push(PendingChange {
                field: "Resolution",
                from: old
                    .map(|m| format!("{} x {}", m.width, m.height))
                    .unwrap_or_else(|| "-".into()),
                to: format!("{} x {}", mode.width, mode.height),
            });
        }
        if old.map(|m| m.refresh) != Some(mode.refresh) {
            out.push(PendingChange {
                field: "Refresh",
                from: old
                    .map(|m| m.refresh.format_hz_compact())
                    .unwrap_or_else(|| "-".into()),
                to: mode.refresh.format_hz_compact(),
            });
        }
    }
    if let Some(scale) = u.scale {
        out.push(PendingChange {
            field: "Scale",
            from: format!("{:.2}", output.scale.0),
            to: format!("{:.2}", scale.0),
        });
    }
    if let Some(pos) = u.position {
        out.push(PendingChange {
            field: "Position",
            from: format!("{}, {}", output.position.x, output.position.y),
            to: format!("{}, {}", pos.x, pos.y),
        });
    }
    if let Some(t) = u.transform {
        out.push(PendingChange {
            field: "Transform",
            from: output.transform.display().to_string(),
            to: t.display().to_string(),
        });
    }
    if let Some(en) = u.enabled {
        out.push(PendingChange {
            field: "Enabled",
            from: if output.enabled { "Yes" } else { "No" }.into(),
            to: if en { "Yes" } else { "No" }.into(),
        });
    }
    out
}

/// Output settings independent of whether they came from Niri, config.kdl,
/// the TUI, or a future CLI. Distinct from [`Output`] (observed runtime
/// state) and [`OutputUpdate`] (a requested patch).
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSettings {
    pub enabled: bool,
    pub mode: Option<Mode>,
    pub scale: Scale,
    pub position: Position,
    pub transform: Transform,
}

impl OutputSettings {
    pub fn from_observed(output: &Output) -> Self {
        Self {
            enabled: output.enabled,
            mode: output.current,
            scale: output.scale,
            position: output.position,
            transform: output.transform,
        }
    }

    /// Sparse patch of fields that differ from observed runtime state.
    /// Used for live `niri msg output` so unchanged properties are not
    /// re-sent (and cannot fail independently).
    pub fn diff_from_observed(&self, output: &Output) -> OutputUpdate {
        OutputUpdate {
            mode: if self.mode != output.current {
                self.mode
            } else {
                None
            },
            scale: if self.scale != output.scale {
                Some(self.scale)
            } else {
                None
            },
            position: if self.position != output.position {
                Some(self.position)
            } else {
                None
            },
            transform: if self.transform != output.transform {
                Some(self.transform)
            } else {
                None
            },
            enabled: if self.enabled != output.enabled {
                Some(self.enabled)
            } else {
                None
            },
        }
    }

    /// Full-field patch of this draft. Used by the persistent save path,
    /// which writes the current editor state rather than a sparse diff.
    pub fn to_update(&self) -> OutputUpdate {
        OutputUpdate {
            mode: self.mode,
            scale: Some(self.scale),
            position: Some(self.position),
            transform: Some(self.transform),
            enabled: Some(self.enabled),
        }
    }

    /// Index of `self.mode` in `output.modes`, or `0` if unknown.
    /// UI-only helper: the domain still identifies modes by value.
    pub fn mode_index(&self, output: &Output) -> usize {
        self.mode
            .and_then(|m| output.modes.iter().position(|x| *x == m))
            .unwrap_or(0)
    }
}

/// Logical (scaled) output size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalSize {
    pub width: u32,
    pub height: u32,
}

/// Deterministic output ordering: enabled outputs first, then by position
/// (row-major: `y`, then `x`), then by name.
///
/// Row-major position order matches the on-screen layout; the name fallback
/// keeps the order stable when positions are equal or unset.
pub fn sort_outputs(outputs: &mut [Output]) {
    outputs.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.position.y.cmp(&b.position.y))
            .then_with(|| a.position.x.cmp(&b.position.x))
            .then_with(|| a.name.as_str().cmp(b.name.as_str()))
    });
}

/// Logical dimensions for a mode at a scale under a transform.
///
/// 90°/270° rotations (including flipped variants) swap width and height;
/// all other transforms preserve them. Niri sizes outputs in scaled pixels;
/// the division result is rounded to the nearest integer.
pub fn logical_dimensions(mode: &Mode, scale: Scale, transform: Transform) -> LogicalSize {
    let (w, h) = if transform.swaps_dimensions() {
        (mode.height, mode.width)
    } else {
        (mode.width, mode.height)
    };
    LogicalSize {
        width: (f64::from(w) / scale.0).round() as u32,
        height: (f64::from(h) / scale.0).round() as u32,
    }
}

/// Layout rectangle for an output, using `draft` when present.
///
/// Disabled outputs yield `None`. Size always comes from
/// [`logical_dimensions`] so TUI layout, hit testing, and later CLI
/// display share one calculation.
pub fn preview_rect(
    output: &Output,
    draft: Option<&OutputSettings>,
) -> Option<(Position, LogicalSize)> {
    let settings = draft
        .cloned()
        .unwrap_or_else(|| OutputSettings::from_observed(output));
    if !settings.enabled {
        return None;
    }
    let mode = settings
        .mode
        .or(output.current)
        .or_else(|| output.modes.first().copied())?;
    Some((
        settings.position,
        logical_dimensions(&mode, settings.scale, settings.transform),
    ))
}

/// Reusable domain validation failures.
#[derive(Debug, Error, PartialEq)]
pub enum ValidationError {
    #[error("refusing to disable \"{0}\": it is the last enabled output")]
    LastOutputDisabled(String),
    #[error("invalid scale {0}: Niri requires 0 < scale <= 10")]
    ScaleOutOfRange(f64),
    #[error("unknown mode {0} for output \"{1}\": not reported by Niri")]
    UnknownMode(String, String),
    #[error("unknown output \"{0}\"")]
    UnknownOutput(String),
}

/// Niri rejects scales at or below 0 and above 10.
pub fn validate_scale(value: f64) -> Result<Scale, ValidationError> {
    if value.is_finite() && value > 0.0 && value <= 10.0 {
        Ok(Scale(value))
    } else {
        Err(ValidationError::ScaleOutOfRange(value))
    }
}

/// The requested mode must be one Niri actually reports for this output.
pub fn validate_mode(output: &Output, mode: Mode) -> Result<(), ValidationError> {
    if output.modes.contains(&mode) {
        Ok(())
    } else {
        Err(ValidationError::UnknownMode(
            mode.display_label(),
            output.name.to_string(),
        ))
    }
}

/// Reject disabling `target` when it is the last enabled output.
///
/// Rules: enabling is always allowed; disabling an already-disabled or
/// unknown output is a no-op and allowed; disabling the sole enabled output
/// is rejected.
pub fn ensure_not_disabling_last_output(
    outputs: &[Output],
    target: &str,
    new_enabled: bool,
) -> Result<(), ValidationError> {
    if new_enabled {
        return Ok(());
    }
    let target_enabled = outputs
        .iter()
        .any(|o| o.name.as_str() == target && o.enabled);
    if !target_enabled {
        return Ok(());
    }
    let others_enabled = outputs
        .iter()
        .any(|o| o.name.as_str() != target && o.enabled);
    if !others_enabled {
        return Err(ValidationError::LastOutputDisabled(target.to_string()));
    }
    Ok(())
}

/// Validate a requested patch against observed outputs.
pub fn validate_update(
    outputs: &[Output],
    name: &str,
    patch: &OutputUpdate,
) -> Result<(), ValidationError> {
    let current = outputs
        .iter()
        .find(|o| o.name.as_str() == name)
        .ok_or_else(|| ValidationError::UnknownOutput(name.to_string()))?;
    if let Some(enabled) = patch.enabled {
        ensure_not_disabling_last_output(outputs, name, enabled)?;
    }
    if let Some(scale) = patch.scale {
        validate_scale(scale.0)?;
    }
    if let Some(mode) = patch.mode {
        validate_mode(current, mode)?;
    }
    Ok(())
}

/// Niri output transform. Single source of truth.
///
/// Niri uses different serializations in different places, kept here as
/// separate explicit conversions:
///
/// * JSON IPC (`niri msg --json outputs`, `logical.transform`) uses Smithay
///   style, e.g. `"Normal"`, `"Flipped90"`.
/// * The config file (`output "..." { transform "..." }`) and live commands
///   (`niri msg output <out> transform <t>`) use lowercase hyphenated form,
///   e.g. `"normal"`, `"flipped-90"`.
///
/// Keeping these conversions separate ensures neither spelling is
/// accidentally written where the other is expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Transform {
    #[default]
    Normal,
    R90,
    R180,
    R270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const ALL: [Transform; 8] = [
        Transform::Normal,
        Transform::R90,
        Transform::R180,
        Transform::R270,
        Transform::Flipped,
        Transform::Flipped90,
        Transform::Flipped180,
        Transform::Flipped270,
    ];

    /// True for 90°/270° rotations (including flipped variants), where the
    /// logical width and height are swapped.
    pub fn swaps_dimensions(self) -> bool {
        matches!(
            self,
            Transform::R90 | Transform::R270 | Transform::Flipped90 | Transform::Flipped270
        )
    }

    /// Parse Niri JSON IPC representation (`logical.transform`).
    pub fn from_ipc(s: &str) -> Result<Self> {
        match s {
            "Normal" => Ok(Transform::Normal),
            "90" | "_90" => Ok(Transform::R90),
            "180" | "_180" => Ok(Transform::R180),
            "270" | "_270" => Ok(Transform::R270),
            "Flipped" => Ok(Transform::Flipped),
            "Flipped90" => Ok(Transform::Flipped90),
            "Flipped180" => Ok(Transform::Flipped180),
            "Flipped270" => Ok(Transform::Flipped270),
            other => anyhow::bail!("unknown Niri IPC transform: {other:?}"),
        }
    }

    /// Serialize to Niri JSON IPC representation.
    pub fn as_ipc_str(self) -> &'static str {
        match self {
            Transform::Normal => "Normal",
            Transform::R90 => "90",
            Transform::R180 => "180",
            Transform::R270 => "270",
            Transform::Flipped => "Flipped",
            Transform::Flipped90 => "Flipped90",
            Transform::Flipped180 => "Flipped180",
            Transform::Flipped270 => "Flipped270",
        }
    }

    /// Parse config-file representation (`transform "..."`).
    pub fn from_config(s: &str) -> Result<Self> {
        match s {
            "normal" => Ok(Transform::Normal),
            "90" => Ok(Transform::R90),
            "180" => Ok(Transform::R180),
            "270" => Ok(Transform::R270),
            "flipped" => Ok(Transform::Flipped),
            "flipped-90" => Ok(Transform::Flipped90),
            "flipped-180" => Ok(Transform::Flipped180),
            "flipped-270" => Ok(Transform::Flipped270),
            other => anyhow::bail!("unknown Niri config transform: {other:?}"),
        }
    }

    /// Serialize to config-file representation.
    pub fn as_config_str(self) -> &'static str {
        match self {
            Transform::Normal => "normal",
            Transform::R90 => "90",
            Transform::R180 => "180",
            Transform::R270 => "270",
            Transform::Flipped => "flipped",
            Transform::Flipped90 => "flipped-90",
            Transform::Flipped180 => "flipped-180",
            Transform::Flipped270 => "flipped-270",
        }
    }

    /// Serialize to `niri msg output <out> transform <t>` representation.
    /// Currently identical to the config representation, but kept as a
    /// separate method so a future Niri divergence cannot silently break us.
    pub fn as_live_str(self) -> &'static str {
        self.as_config_str()
    }

    /// Human-readable label for the TUI.
    pub fn display(self) -> &'static str {
        match self {
            Transform::Normal => "Normal",
            Transform::R90 => "90°",
            Transform::R180 => "180°",
            Transform::R270 => "270°",
            Transform::Flipped => "Flipped",
            Transform::Flipped90 => "Flipped 90°",
            Transform::Flipped180 => "Flipped 180°",
            Transform::Flipped270 => "Flipped 270°",
        }
    }
}

impl std::fmt::Display for Transform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, enabled: bool, x: i32, y: i32) -> Output {
        Output {
            name: OutputName::from(name),
            enabled,
            modes: vec![],
            current: None,
            position: Position { x, y },
            scale: Scale(1.0),
            transform: Transform::Normal,
            make: None,
            model: None,
        }
    }

    #[test]
    fn ipc_roundtrips_cover_every_variant() {
        let cases = [
            (Transform::Normal, "Normal"),
            (Transform::R90, "90"),
            (Transform::R180, "180"),
            (Transform::R270, "270"),
            (Transform::Flipped, "Flipped"),
            (Transform::Flipped90, "Flipped90"),
            (Transform::Flipped180, "Flipped180"),
            (Transform::Flipped270, "Flipped270"),
        ];
        assert_eq!(Transform::ALL.len(), cases.len());
        for (t, s) in cases {
            assert_eq!(t.as_ipc_str(), s);
            assert_eq!(Transform::from_ipc(s).unwrap(), t);
        }
    }

    #[test]
    fn config_spelling_uses_lowercase_hyphenated_forms() {
        let cases = [
            (Transform::Normal, "normal"),
            (Transform::R90, "90"),
            (Transform::R180, "180"),
            (Transform::R270, "270"),
            (Transform::Flipped, "flipped"),
            (Transform::Flipped90, "flipped-90"),
            (Transform::Flipped180, "flipped-180"),
            (Transform::Flipped270, "flipped-270"),
        ];
        for (t, s) in cases {
            assert_eq!(t.as_config_str(), s);
            assert_eq!(t.as_live_str(), s);
            assert_eq!(Transform::from_config(s).unwrap(), t);
        }
    }

    #[test]
    fn ipc_and_config_representations_stay_distinct() {
        assert_eq!(Transform::Flipped90.as_ipc_str(), "Flipped90");
        assert_eq!(Transform::Flipped90.as_config_str(), "flipped-90");
        assert!(Transform::from_config("Flipped90").is_err());
        assert!(Transform::from_ipc("flipped-90").is_err());
    }

    #[test]
    fn unknown_transforms_are_errors() {
        assert!(Transform::from_ipc("sideways").is_err());
        assert!(Transform::from_config("sideways").is_err());
        assert!(Transform::from_ipc("").is_err());
    }

    #[test]
    fn display_labels_are_unique_and_nonempty() {
        use std::collections::HashSet;
        let labels: HashSet<_> = Transform::ALL.iter().map(|t| t.display()).collect();
        assert_eq!(labels.len(), Transform::ALL.len());
        assert!(labels.iter().all(|l| !l.is_empty()));
    }

    #[test]
    fn swaps_dimensions_only_for_quarter_turns() {
        let swapped = [
            Transform::R90,
            Transform::R270,
            Transform::Flipped90,
            Transform::Flipped270,
        ];
        for t in Transform::ALL {
            assert_eq!(t.swaps_dimensions(), swapped.contains(&t), "{t:?}");
        }
    }

    #[test]
    fn logical_dimensions_cover_all_transforms() {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        let plain = LogicalSize {
            width: 1920,
            height: 1080,
        };
        let swapped = LogicalSize {
            width: 1080,
            height: 1920,
        };
        for t in Transform::ALL {
            let got = logical_dimensions(&mode, Scale(1.0), t);
            assert_eq!(
                got,
                if t.swaps_dimensions() { swapped } else { plain },
                "{t:?}"
            );
        }
    }

    #[test]
    fn logical_dimensions_apply_scale_with_rounding() {
        let mode = Mode {
            width: 2560,
            height: 1440,
            refresh: MilliHz(59951),
            preferred: true,
        };
        assert_eq!(
            logical_dimensions(&mode, Scale(1.25), Transform::Normal),
            LogicalSize {
                width: 2048,
                height: 1152
            }
        );
        assert_eq!(
            logical_dimensions(&mode, Scale(1.5), Transform::R90),
            LogicalSize {
                width: 960,
                height: 1707
            }
        );
    }

    #[test]
    fn refresh_formatting_matches_niri_three_decimals() {
        assert_eq!(MilliHz(144000).format_hz(), "144.000 Hz");
        assert_eq!(MilliHz(59951).format_hz(), "59.951 Hz");
        assert_eq!(MilliHz(60000).format_hz(), "60.000 Hz");
        assert_eq!(MilliHz(144000).format_hz_compact(), "144 Hz");
        assert_eq!(MilliHz(59951).format_hz_compact(), "59.951 Hz");
    }

    #[test]
    fn mode_strings_match_niri_selectors() {
        let mode = Mode {
            width: 2560,
            height: 1440,
            refresh: MilliHz(143981),
            preferred: false,
        };
        assert_eq!(mode.config_string(), "2560x1440@143.981");
        assert_eq!(mode.display_label(), "2560x1440@143.981Hz");
    }

    #[test]
    fn ordering_is_enabled_then_row_major_then_name() {
        let mut outputs = vec![
            output("b-off", false, 0, 0),
            output("DP-2", true, 1920, 0),
            output("DP-1", true, 0, 0),
            output("a-off", false, 0, 0),
            output("DP-3", true, 0, 1080),
        ];
        sort_outputs(&mut outputs);
        let names: Vec<&str> = outputs.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, vec!["DP-1", "DP-2", "DP-3", "a-off", "b-off"]);
    }

    #[test]
    fn scale_validation_matches_niri_bounds() {
        assert!(validate_scale(1.0).is_ok());
        assert!(validate_scale(0.5).is_ok());
        assert!(validate_scale(10.0).is_ok());
        assert!(matches!(
            validate_scale(0.0),
            Err(ValidationError::ScaleOutOfRange(_))
        ));
        assert!(matches!(
            validate_scale(-1.0),
            Err(ValidationError::ScaleOutOfRange(_))
        ));
        assert!(matches!(
            validate_scale(10.5),
            Err(ValidationError::ScaleOutOfRange(_))
        ));
        assert!(matches!(
            validate_scale(f64::NAN),
            Err(ValidationError::ScaleOutOfRange(_))
        ));
    }

    #[test]
    fn mode_membership_uses_exact_integer_equality() {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        let mut out = output("eDP-1", true, 0, 0);
        out.modes.push(mode);
        assert!(validate_mode(&out, mode).is_ok());
        // Same pixels, different refresh: a different mode.
        let other = Mode {
            refresh: MilliHz(60002),
            ..mode
        };
        assert!(matches!(
            validate_mode(&out, other),
            Err(ValidationError::UnknownMode(_, _))
        ));
    }

    #[test]
    fn disabling_sole_enabled_output_is_rejected() {
        let outputs = vec![output("eDP-1", true, 0, 0)];
        let err = ensure_not_disabling_last_output(&outputs, "eDP-1", false).unwrap_err();
        assert!(matches!(err, ValidationError::LastOutputDisabled(_)));
        assert!(err.to_string().contains("last enabled output"));
    }

    #[test]
    fn disabling_one_of_two_is_allowed() {
        let outputs = vec![
            output("eDP-1", true, 0, 0),
            output("HDMI-A-1", true, 1920, 0),
        ];
        ensure_not_disabling_last_output(&outputs, "eDP-1", false).unwrap();
    }

    #[test]
    fn enabling_is_always_allowed() {
        let outputs = vec![output("eDP-1", true, 0, 0)];
        ensure_not_disabling_last_output(&outputs, "eDP-1", true).unwrap();
        let disabled = vec![output("eDP-1", false, 0, 0)];
        ensure_not_disabling_last_output(&disabled, "eDP-1", true).unwrap();
    }

    #[test]
    fn disabling_already_disabled_or_unknown_output_is_allowed() {
        let outputs = vec![output("eDP-1", true, 0, 0), output("HDMI-A-1", false, 0, 0)];
        ensure_not_disabling_last_output(&outputs, "HDMI-A-1", false).unwrap();
        ensure_not_disabling_last_output(&outputs, "DP-99", false).unwrap();
    }

    #[test]
    fn empty_patch_reports_empty() {
        assert!(OutputUpdate::default().is_empty());
        let patch = OutputUpdate {
            scale: Some(Scale(1.0)),
            ..Default::default()
        };
        assert!(!patch.is_empty());
    }

    #[test]
    fn settings_round_trip_to_update() {
        let mut out = output("eDP-1", true, 10, 20);
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        out.modes.push(mode);
        out.current = Some(mode);
        out.scale = Scale(1.25);
        out.transform = Transform::R90;
        let settings = OutputSettings::from_observed(&out);
        assert_eq!(settings.mode_index(&out), 0);
        let patch = settings.to_update();
        assert_eq!(patch.mode, Some(mode));
        assert_eq!(patch.scale, Some(Scale(1.25)));
        assert_eq!(patch.position, Some(Position { x: 10, y: 20 }));
        assert_eq!(patch.transform, Some(Transform::R90));
        assert_eq!(patch.enabled, Some(true));
    }

    #[test]
    fn diff_from_observed_is_sparse() {
        let mut out = output("eDP-1", true, 0, 0);
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        out.modes.push(mode);
        out.current = Some(mode);
        let mut draft = OutputSettings::from_observed(&out);
        assert!(draft.diff_from_observed(&out).is_empty());
        draft.scale = Scale(1.25);
        let patch = draft.diff_from_observed(&out);
        assert_eq!(patch.scale, Some(Scale(1.25)));
        assert!(patch.mode.is_none());
        assert!(patch.position.is_none());
        assert!(patch.transform.is_none());
        assert!(patch.enabled.is_none());
    }

    #[test]
    fn unique_resolutions_collapse_refresh_duplicates() {
        let modes = vec![
            Mode {
                width: 1920,
                height: 1080,
                refresh: MilliHz(144000),
                preferred: true,
            },
            Mode {
                width: 1920,
                height: 1080,
                refresh: MilliHz(60000),
                preferred: false,
            },
            Mode {
                width: 2560,
                height: 1440,
                refresh: MilliHz(59951),
                preferred: true,
            },
        ];
        assert_eq!(unique_resolutions(&modes), vec![(2560, 1440), (1920, 1080)]);
        let picked = select_mode(&modes, 1920, 1080, Some(MilliHz(60000))).unwrap();
        assert_eq!(picked.refresh, MilliHz(60000));
        let pref = select_mode(&modes, 1920, 1080, None).unwrap();
        assert!(pref.preferred);
    }

    #[test]
    fn pending_changes_lists_only_diffs() {
        let mut out = output("eDP-1", true, 0, 0);
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        out.modes.push(mode);
        out.current = Some(mode);
        let mut draft = OutputSettings::from_observed(&out);
        assert!(pending_changes(&out, &draft).is_empty());
        draft.scale = Scale(1.25);
        draft.position = Position { x: 100, y: 0 };
        let lines = pending_changes(&out, &draft);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].field, "Scale");
        assert!(lines[0].line().contains("1.00"));
        assert!(lines[0].line().contains("1.25"));
    }

    #[test]
    fn preview_rect_uses_draft_geometry_and_skips_disabled() {
        let mut out = output("eDP-1", true, 0, 0);
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(60000),
            preferred: true,
        };
        out.modes.push(mode);
        out.current = Some(mode);
        let (pos, size) = preview_rect(&out, None).unwrap();
        assert_eq!(pos, Position { x: 0, y: 0 });
        assert_eq!(
            size,
            LogicalSize {
                width: 1920,
                height: 1080
            }
        );

        let mut draft = OutputSettings::from_observed(&out);
        draft.position = Position { x: 100, y: 50 };
        draft.transform = Transform::R90;
        draft.scale = Scale(2.0);
        let (pos, size) = preview_rect(&out, Some(&draft)).unwrap();
        assert_eq!(pos, Position { x: 100, y: 50 });
        assert_eq!(
            size,
            LogicalSize {
                width: 540,
                height: 960
            }
        );

        draft.enabled = false;
        assert!(preview_rect(&out, Some(&draft)).is_none());
    }

    #[test]
    fn validate_update_covers_unknown_output_and_bad_scale() {
        let outputs = vec![output("eDP-1", true, 0, 0)];
        let err = validate_update(&outputs, "DP-99", &OutputUpdate::default()).unwrap_err();
        assert!(matches!(err, ValidationError::UnknownOutput(_)));
        let bad = OutputUpdate {
            scale: Some(Scale(0.0)),
            ..Default::default()
        };
        assert!(matches!(
            validate_update(&outputs, "eDP-1", &bad),
            Err(ValidationError::ScaleOutOfRange(_))
        ));
    }

    #[test]
    fn ipc_accepts_smithay_underscore_aliases() {
        assert_eq!(Transform::from_ipc("_90").unwrap(), Transform::R90);
        assert_eq!(Transform::from_ipc("_180").unwrap(), Transform::R180);
        assert_eq!(Transform::from_ipc("_270").unwrap(), Transform::R270);
        assert_eq!(Transform::from_ipc("90").unwrap(), Transform::R90);
    }
}
