#![allow(dead_code)]

use anyhow::Result;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct NiriOutputs {
    #[serde(flatten)]
    pub outputs: HashMap<String, OutputInfo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OutputInfo {
    pub name: String,
    pub modes: Vec<ModeInfo>,
    #[serde(rename = "current_mode")]
    pub current_mode: usize,
    pub logical: LogicalInfo,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModeInfo {
    pub width: u32,
    pub height: u32,
    #[serde(rename = "refresh_rate")]
    pub refresh_rate: u32,
}

impl ModeInfo {
    pub fn label(&self) -> String {
        let hz = self.refresh_rate as f64 / 1000.0;
        format!("{}x{}@{:.3}Hz", self.width, self.height, hz)
    }

    pub fn mode_string(&self) -> String {
        let hz = self.refresh_rate as f64 / 1000.0;
        format!("{}x{}@{:.3}", self.width, self.height, hz)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogicalInfo {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub transform: String,
}

#[derive(Debug, Clone)]
pub struct OutputSettings {
    pub enable: bool,
    pub mode_index: usize,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
}

impl OutputSettings {
    pub fn from_output(info: &OutputInfo) -> Self {
        Self {
            enable: is_enabled(info),
            mode_index: info.current_mode,
            scale: info.logical.scale,
            x: info.logical.x,
            y: info.logical.y,
            transform: Transform::from_ipc(&info.logical.transform).unwrap_or(Transform::Normal),
        }
    }
}

/// An output counts as enabled when Niri reports a non-zero logical size.
/// Niri reports `width: 0, height: 0` for `off` outputs.
pub fn is_enabled(info: &OutputInfo) -> bool {
    info.logical.width > 0 && info.logical.height > 0
}

/// Reject disabling `target` when it is the last enabled output.
///
/// Pure domain validation: no I/O, no TUI. Later reusable from CLI/live paths.
///
/// Rules:
/// - enabling (or keeping enabled) is always allowed;
/// - disabling an already-disabled or unknown output is a no-op, allowed;
/// - disabling the sole enabled output is rejected.
pub fn ensure_not_disabling_last_output(
    outputs: &HashMap<String, OutputInfo>,
    target: &str,
    new_enabled: bool,
) -> Result<()> {
    if new_enabled {
        return Ok(());
    }
    let target_currently_enabled = outputs.get(target).is_some_and(is_enabled);
    if !target_currently_enabled {
        return Ok(());
    }
    let other_enabled = outputs
        .iter()
        .filter(|(name, _)| name.as_str() != target)
        .filter(|(_, info)| is_enabled(info))
        .count();
    if other_enabled == 0 {
        anyhow::bail!("refusing to disable \"{target}\": it is the last enabled output");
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

    /// Parse Niri JSON IPC representation (`logical.transform`).
    pub fn from_ipc(s: &str) -> Result<Self> {
        match s {
            "Normal" => Ok(Transform::Normal),
            "90" => Ok(Transform::R90),
            "180" => Ok(Transform::R180),
            "270" => Ok(Transform::R270),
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

    fn info(name: &str, enabled: bool) -> OutputInfo {
        OutputInfo {
            name: name.to_string(),
            modes: vec![],
            current_mode: 0,
            logical: LogicalInfo {
                x: 0,
                y: 0,
                width: if enabled { 1920 } else { 0 },
                height: if enabled { 1080 } else { 0 },
                scale: 1.0,
                transform: "Normal".to_string(),
            },
        }
    }

    fn map(entries: &[(&str, bool)]) -> HashMap<String, OutputInfo> {
        entries
            .iter()
            .map(|(n, e)| ((*n).to_string(), info(n, *e)))
            .collect()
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
        // The whole point of the enum: Smithay IPC casing must never leak
        // into the config file.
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
    fn from_output_maps_ipc_transform_and_falls_back() {
        let mut good = info("eDP-1", true);
        good.logical.transform = "Flipped180".to_string();
        assert_eq!(
            OutputSettings::from_output(&good).transform,
            Transform::Flipped180
        );

        let mut bad = info("eDP-1", true);
        bad.logical.transform = "sideways".to_string();
        assert_eq!(
            OutputSettings::from_output(&bad).transform,
            Transform::Normal
        );
    }

    #[test]
    fn disabling_sole_enabled_output_is_rejected() {
        let outputs = map(&[("eDP-1", true)]);
        let err = ensure_not_disabling_last_output(&outputs, "eDP-1", false).unwrap_err();
        assert!(err.to_string().contains("last enabled output"));
    }

    #[test]
    fn disabling_one_of_two_is_allowed() {
        let outputs = map(&[("eDP-1", true), ("HDMI-A-1", true)]);
        ensure_not_disabling_last_output(&outputs, "eDP-1", false).unwrap();
    }

    #[test]
    fn enabling_is_always_allowed() {
        let outputs = map(&[("eDP-1", true)]);
        ensure_not_disabling_last_output(&outputs, "eDP-1", true).unwrap();
        let disabled = map(&[("eDP-1", false)]);
        ensure_not_disabling_last_output(&disabled, "eDP-1", true).unwrap();
    }

    #[test]
    fn disabling_already_disabled_output_is_allowed() {
        let outputs = map(&[("eDP-1", true), ("HDMI-A-1", false)]);
        ensure_not_disabling_last_output(&outputs, "HDMI-A-1", false).unwrap();
    }

    #[test]
    fn disabling_unknown_output_is_allowed() {
        let outputs = map(&[("eDP-1", true)]);
        ensure_not_disabling_last_output(&outputs, "DP-99", false).unwrap();
    }
}
