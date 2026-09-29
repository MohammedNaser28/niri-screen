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

    /// Overlay this sparse patch onto observed runtime fields.
    pub fn apply_to_observed(&self, output: &mut Output) {
        if let Some(mode) = self.mode {
            output.current = Some(mode);
        }
        if let Some(scale) = self.scale {
            output.scale = scale;
        }
        if let Some(position) = self.position {
            output.position = position;
        }
        if let Some(transform) = self.transform {
            output.transform = transform;
        }
        if let Some(enabled) = self.enabled {
            output.enabled = enabled;
            if !enabled {
                output.current = None;
            }
        }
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

    /// Write these settings onto an observed [`Output`]. Used after a
    /// successful apply so Core's snapshot matches what was requested even
    /// when a backend refresh still returns pre-apply runtime data.
    pub fn write_to_observed(&self, output: &mut Output) {
        output.enabled = self.enabled;
        output.scale = self.scale;
        output.position = self.position;
        output.transform = self.transform;
        if !self.enabled {
            output.current = None;
        } else if let Some(mode) = self.mode {
            output.current = Some(mode);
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

/// World-space output rectangle in Niri global logical coordinates.
///
/// Position is the logical position; dimensions are logical dimensions, so
/// scale and transform are already accounted for (see
/// [`logical_dimensions`]). No Ratatui dependency: this is pure Niri world
/// geometry shared by validation, layout, and hit testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl OutputRect {
    /// Right edge in logical pixels, computed in `i64` so large positions
    /// plus widths cannot overflow.
    pub fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    /// Bottom edge in logical pixels.
    pub fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }
}

/// Positive-area intersection of two world rectangles, in logical pixels.
///
/// Edge-touching (`a.right == b.left`, `a.bottom == b.top`, corners) is
/// NOT an overlap: Niri only repositions outputs whose areas intersect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlap {
    pub x_overlap: u32,
    pub y_overlap: u32,
}

impl Overlap {
    pub fn area(self) -> u64 {
        u64::from(self.x_overlap) * u64::from(self.y_overlap)
    }
}

/// Positive-area intersection of `a` and `b`, or `None` when they merely
/// touch or are disjoint.
pub fn rect_overlap(a: &OutputRect, b: &OutputRect) -> Option<Overlap> {
    let x_overlap = a.right().min(b.right()) - i64::from(a.x.max(b.x));
    let y_overlap = a.bottom().min(b.bottom()) - i64::from(a.y.max(b.y));
    if x_overlap > 0 && y_overlap > 0 {
        Some(Overlap {
            // Bounded by both widths/heights, so the `u32` range holds.
            x_overlap: u32::try_from(x_overlap).unwrap_or(u32::MAX),
            y_overlap: u32::try_from(y_overlap).unwrap_or(u32::MAX),
        })
    } else {
        None
    }
}

/// One overlapping pair in a draft layout, with the rectangles that
/// produced it so messages can name positions and extents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutOverlap {
    pub first: String,
    pub second: String,
    pub first_rect: OutputRect,
    pub second_rect: OutputRect,
    pub overlap: Overlap,
}

/// Check every pair in a complete draft world for positive-area
/// intersection.
///
/// Each entry is `(observed output, desired settings)`; entries whose
/// desired state is disabled (or has no known mode) occupy no space and
/// are skipped. Pair order follows entry order, so results are
/// deterministic.
pub fn find_layout_overlaps(entries: &[(Output, OutputSettings)]) -> Vec<LayoutOverlap> {
    let rects: Vec<(String, OutputRect)> = entries
        .iter()
        .filter_map(|(output, settings)| {
            let (pos, size) = preview_rect(output, Some(settings))?;
            Some((
                output.name.to_string(),
                OutputRect {
                    x: pos.x,
                    y: pos.y,
                    width: size.width,
                    height: size.height,
                },
            ))
        })
        .collect();
    let mut out = Vec::new();
    for (i, (first, a)) in rects.iter().enumerate() {
        for (second, b) in rects.iter().skip(i + 1) {
            if let Some(overlap) = rect_overlap(a, b) {
                out.push(LayoutOverlap {
                    first: first.clone(),
                    second: second.clone(),
                    first_rect: *a,
                    second_rect: *b,
                    overlap,
                });
            }
        }
    }
    out
}

/// Human-readable refusal message for overlapping draft layouts, e.g.
/// `Cannot apply layout:\n  eDP-1 (631,456) overlaps HDMI-A-1 (2446,475)
/// by 105 × 1061 logical px.`
pub fn format_layout_overlaps(overlaps: &[LayoutOverlap]) -> String {
    let mut lines = vec!["Cannot apply layout:".to_string()];
    for o in overlaps {
        lines.push(format!(
            "  {} ({},{}) overlaps {} ({},{}) by {} × {} logical px.",
            o.first,
            o.first_rect.x,
            o.first_rect.y,
            o.second,
            o.second_rect.x,
            o.second_rect.y,
            o.overlap.x_overlap,
            o.overlap.y_overlap,
        ));
    }
    lines.join("\n")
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
    #[error("{0}")]
    OverlappingLayout(String),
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

    /// Parse a user-facing transform token (CLI / docs).
    ///
    /// Accepts config spellings (`normal`, `flipped-90`) plus a few aliases
    /// (`90`, `flipped90`). IPC-only spellings are not required here.
    pub fn from_user(s: &str) -> Result<Self, ParseError> {
        let key = s.trim().to_ascii_lowercase();
        match key.as_str() {
            "normal" | "0" => Ok(Transform::Normal),
            "90" => Ok(Transform::R90),
            "180" => Ok(Transform::R180),
            "270" => Ok(Transform::R270),
            "flipped" => Ok(Transform::Flipped),
            "flipped-90" | "flipped90" | "flipped_90" => Ok(Transform::Flipped90),
            "flipped-180" | "flipped180" | "flipped_180" => Ok(Transform::Flipped180),
            "flipped-270" | "flipped270" | "flipped_270" => Ok(Transform::Flipped270),
            _ => Err(ParseError::Transform(s.to_string())),
        }
    }
}

impl std::fmt::Display for Transform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.display())
    }
}

/// User-input parse failures (CLI and other frontends). Distinct from
/// [`ValidationError`], which is about whether a parsed value is legal
/// against observed Niri state.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("invalid mode '{0}': expected WIDTHxHEIGHT or WIDTHxHEIGHT@REFRESH")]
    Mode(String),
    #[error(
        "invalid transform '{0}': expected normal, 90, 180, 270, flipped, flipped-90, flipped-180, or flipped-270"
    )]
    Transform(String),
    #[error("invalid refresh rate '{0}'")]
    Refresh(String),
}

/// Parsed mode selector before matching against an output's reported modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeSpec {
    pub width: u32,
    pub height: u32,
    pub refresh: Option<MilliHz>,
}

impl ModeSpec {
    pub fn label(self) -> String {
        match self.refresh {
            Some(r) => format!("{}x{}@{:.3}", self.width, self.height, r.as_hz()),
            None => format!("{}x{}", self.width, self.height),
        }
    }
}

impl MilliHz {
    /// Parse a Hertz token such as `144` or `143.981` into milli-Hz.
    pub fn parse_hz_token(s: &str) -> Result<Self, ParseError> {
        let hz: f64 = s
            .trim()
            .parse()
            .map_err(|_| ParseError::Refresh(s.to_string()))?;
        if !hz.is_finite() || hz <= 0.0 {
            return Err(ParseError::Refresh(s.to_string()));
        }
        Ok(MilliHz((hz * 1000.0).round() as u32))
    }
}

/// Parse `2560x1440` or `2560x1440@143.981`.
pub fn parse_mode_spec(s: &str) -> Result<ModeSpec, ParseError> {
    let normalized = s.trim().replace(['×', 'X'], "x");
    let (res, refresh) = match normalized.split_once('@') {
        Some((res, rest)) => (res, Some(rest)),
        None => (normalized.as_str(), None),
    };
    let (w, h) = res
        .split_once('x')
        .ok_or_else(|| ParseError::Mode(s.to_string()))?;
    let width: u32 = w
        .trim()
        .parse()
        .map_err(|_| ParseError::Mode(s.to_string()))?;
    let height: u32 = h
        .trim()
        .parse()
        .map_err(|_| ParseError::Mode(s.to_string()))?;
    if width == 0 || height == 0 {
        return Err(ParseError::Mode(s.to_string()));
    }
    let refresh = match refresh {
        Some(r) => Some(MilliHz::parse_hz_token(r).map_err(|_| ParseError::Mode(s.to_string()))?),
        None => None,
    };
    Ok(ModeSpec {
        width,
        height,
        refresh,
    })
}

/// Resolve a parsed mode spec against modes Niri reported for `output`.
pub fn resolve_mode(output: &Output, spec: ModeSpec) -> Result<Mode, ValidationError> {
    if let Some(refresh) = spec.refresh {
        return output
            .modes
            .iter()
            .copied()
            .find(|m| m.width == spec.width && m.height == spec.height && m.refresh == refresh)
            .ok_or_else(|| ValidationError::UnknownMode(spec.label(), output.name.to_string()));
    }
    select_mode(&output.modes, spec.width, spec.height, None)
        .ok_or_else(|| ValidationError::UnknownMode(spec.label(), output.name.to_string()))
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

        draft.position = Position { x: 9126, y: 1247 };
        draft.scale = Scale(1.0);
        draft.transform = Transform::Normal;
        let (pos, _) = preview_rect(&out, Some(&draft)).unwrap();
        assert_eq!(pos, Position { x: 9126, y: 1247 });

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

    #[test]
    fn parse_mode_spec_accepts_with_and_without_refresh() {
        let a = parse_mode_spec("2560x1440@143.981").unwrap();
        assert_eq!(
            a,
            ModeSpec {
                width: 2560,
                height: 1440,
                refresh: Some(MilliHz(143981))
            }
        );
        let b = parse_mode_spec("1920x1080").unwrap();
        assert_eq!(b.width, 1920);
        assert!(b.refresh.is_none());
        assert!(parse_mode_spec("nope").is_err());
        assert!(parse_mode_spec("2560x1440@").is_err());
    }

    #[test]
    fn from_user_transform_aliases() {
        assert_eq!(Transform::from_user("normal").unwrap(), Transform::Normal);
        assert_eq!(Transform::from_user("90").unwrap(), Transform::R90);
        assert_eq!(
            Transform::from_user("flipped-90").unwrap(),
            Transform::Flipped90
        );
        assert_eq!(
            Transform::from_user("flipped90").unwrap(),
            Transform::Flipped90
        );
        assert!(Transform::from_user("sideways").is_err());
    }

    #[test]
    fn resolve_mode_matches_exact_refresh_or_selects() {
        let mut out = output("eDP-1", true, 0, 0);
        let hi = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        let lo = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(60000),
            preferred: false,
        };
        out.modes = vec![hi, lo];
        assert_eq!(
            resolve_mode(
                &out,
                ModeSpec {
                    width: 1920,
                    height: 1080,
                    refresh: Some(MilliHz(60000))
                }
            )
            .unwrap(),
            lo
        );
        assert_eq!(
            resolve_mode(
                &out,
                ModeSpec {
                    width: 1920,
                    height: 1080,
                    refresh: None
                }
            )
            .unwrap(),
            hi
        );
        assert!(resolve_mode(
            &out,
            ModeSpec {
                width: 800,
                height: 600,
                refresh: None
            }
        )
        .is_err());
    }

    fn rect(x: i32, y: i32, w: u32, h: u32) -> OutputRect {
        OutputRect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    #[test]
    fn reported_session_overlap_is_detected_with_exact_amounts() {
        // Real session from the bug report: eDP-1 right edge 631+1920=2551
        // overlaps HDMI-A-1 left edge 2446 by 105 logical pixels.
        let edp = rect(631, 456, 1920, 1080);
        let hdmi = rect(2446, 475, 2560, 1440);
        let overlap = rect_overlap(&edp, &hdmi).expect("must overlap");
        assert_eq!(overlap.x_overlap, 105);
        assert_eq!(overlap.y_overlap, 1536 - 475);
        assert_eq!(overlap.area(), 105 * 1061);
        // Symmetric.
        assert_eq!(rect_overlap(&hdmi, &edp), Some(overlap));
    }

    #[test]
    fn touching_edges_are_valid_not_overlaps() {
        // Shared vertical edge.
        assert_eq!(
            rect_overlap(&rect(0, 0, 1920, 1080), &rect(1920, 0, 2560, 1440)),
            None
        );
        // Shared horizontal edge.
        assert_eq!(
            rect_overlap(&rect(0, 0, 1920, 1080), &rect(0, 1080, 2560, 1440)),
            None
        );
        // Negative coordinates, touching at x=0.
        assert_eq!(
            rect_overlap(&rect(-1920, 0, 1920, 1080), &rect(0, 0, 2560, 1440)),
            None
        );
        // Corner touch only.
        assert_eq!(
            rect_overlap(&rect(0, 0, 1920, 1080), &rect(1920, 1080, 800, 600)),
            None
        );
        // One pixel of real intersection is an overlap.
        assert_eq!(
            rect_overlap(&rect(0, 0, 1920, 1080), &rect(1919, 0, 800, 600)),
            Some(Overlap {
                x_overlap: 1,
                y_overlap: 600
            })
        );
    }

    #[test]
    fn overlap_covers_containment_and_identity() {
        let big = rect(0, 0, 4000, 2000);
        let small = rect(100, 100, 800, 600);
        assert_eq!(
            rect_overlap(&big, &small),
            Some(Overlap {
                x_overlap: 800,
                y_overlap: 600
            })
        );
        assert_eq!(
            rect_overlap(&small, &small),
            Some(Overlap {
                x_overlap: 800,
                y_overlap: 600
            })
        );
        assert_eq!(
            rect_overlap(&rect(0, 0, 100, 100), &rect(500, 500, 100, 100)),
            None
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn overlap_output(
        name: &str,
        enabled: bool,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        scale: f64,
        transform: Transform,
    ) -> (Output, OutputSettings) {
        let mode = Mode {
            width: w,
            height: h,
            refresh: MilliHz(60000),
            preferred: true,
        };
        let output = Output {
            name: OutputName::from(name),
            enabled,
            modes: vec![mode],
            current: enabled.then_some(mode),
            position: Position { x, y },
            scale: Scale(1.0),
            transform: Transform::Normal,
            make: None,
            model: None,
        };
        let settings = OutputSettings {
            enabled,
            mode: enabled.then_some(mode),
            scale: Scale(scale),
            position: Position { x, y },
            transform,
        };
        (output, settings)
    }

    #[test]
    fn layout_rects_use_logical_dimensions_scale_and_rotation() {
        // 3840x2160 at scale 2.0 is 1920x1080 logically: touching, no overlap.
        let entries = vec![
            overlap_output("A", true, 0, 0, 3840, 2160, 2.0, Transform::Normal),
            overlap_output("B", true, 1920, 0, 1920, 1080, 1.0, Transform::Normal),
        ];
        assert!(find_layout_overlaps(&entries).is_empty());

        // 90-degree rotations swap width/height for every rotated variant.
        for t in [
            Transform::R90,
            Transform::R270,
            Transform::Flipped90,
            Transform::Flipped270,
        ] {
            // 1080x1920 physical, rotated, scale 1: 1920x1080 logical.
            let entries = vec![
                overlap_output("A", true, 0, 0, 1080, 1920, 1.0, t),
                overlap_output("B", true, 1920, 0, 1920, 1080, 1.0, Transform::Normal),
            ];
            assert!(find_layout_overlaps(&entries).is_empty(), "{t:?}");
            // One pixel left shifts into a 1px overlap.
            let entries = vec![
                overlap_output("A", true, 0, 0, 1080, 1920, 1.0, t),
                overlap_output("B", true, 1919, 0, 1920, 1080, 1.0, Transform::Normal),
            ];
            let overlaps = find_layout_overlaps(&entries);
            assert_eq!(overlaps.len(), 1, "{t:?}");
            assert_eq!(overlaps[0].overlap.x_overlap, 1);
        }

        // Non-swapping transforms keep physical orientation.
        for t in [
            Transform::Normal,
            Transform::R180,
            Transform::Flipped,
            Transform::Flipped180,
        ] {
            let entries = vec![
                overlap_output("A", true, 0, 0, 1080, 1920, 1.0, t),
                overlap_output("B", true, 1080, 0, 1920, 1080, 1.0, Transform::Normal),
            ];
            assert!(find_layout_overlaps(&entries).is_empty(), "{t:?}");
        }
    }

    #[test]
    fn find_layout_overlaps_skips_disabled_outputs() {
        let entries = vec![
            overlap_output("A", true, 0, 0, 1920, 1080, 1.0, Transform::Normal),
            overlap_output("B", false, 100, 100, 1920, 1080, 1.0, Transform::Normal),
        ];
        assert!(find_layout_overlaps(&entries).is_empty());
    }

    #[test]
    fn find_layout_overlaps_reports_all_pairs_deterministically() {
        let entries = vec![
            overlap_output("A", true, 0, 0, 2000, 2000, 1.0, Transform::Normal),
            overlap_output("B", true, 1000, 1000, 2000, 2000, 1.0, Transform::Normal),
            overlap_output("C", true, 1500, 1500, 2000, 2000, 1.0, Transform::Normal),
        ];
        let overlaps = find_layout_overlaps(&entries);
        assert_eq!(overlaps.len(), 3);
        assert_eq!(
            overlaps
                .iter()
                .map(|o| (o.first.as_str(), o.second.as_str()))
                .collect::<Vec<_>>(),
            vec![("A", "B"), ("A", "C"), ("B", "C")]
        );
        let msg = format_layout_overlaps(&overlaps);
        assert!(msg.starts_with("Cannot apply layout:"), "{msg}");
        assert!(msg.contains("A (0,0) overlaps B (1000,1000)"), "{msg}");
    }
}
