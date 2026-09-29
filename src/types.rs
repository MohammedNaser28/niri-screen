//! Niri runtime (JSON IPC) representation.
//!
//! These types mirror `niri msg --json outputs` / `focused-output` as closely
//! as serde allows. Extra fields Niri may add are ignored. Conversion into
//! [`crate::domain`] happens only at the backend boundary and must never leak
//! into the TUI or application core.

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct NiriOutputs {
    #[serde(flatten)]
    pub outputs: std::collections::HashMap<String, NiriOutput>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NiriOutput {
    pub name: String,
    #[serde(default)]
    pub make: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Serial can be a string, a number, or null depending on the monitor.
    #[serde(default, deserialize_with = "opt_string")]
    pub serial: Option<String>,
    pub modes: Vec<NiriMode>,
    /// Mode index into `modes`. `null` / missing when the output is off.
    #[serde(default)]
    pub current_mode: Option<usize>,
    /// Present when the output is enabled; `null` when disabled.
    #[serde(default)]
    pub logical: Option<NiriLogical>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NiriMode {
    pub width: u32,
    pub height: u32,
    #[serde(rename = "refresh_rate")]
    pub refresh_rate: u32,
    #[serde(default)]
    pub is_preferred: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NiriLogical {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub transform: String,
}

/// Tolerant `Option<String>` deserializer: accepts strings, numbers,
/// booleans, and null. Niri monitor metadata is not strictly typed.
fn opt_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserializer.deserialize_option(OptString)
}

struct OptString;

impl<'de> serde::de::Visitor<'de> for OptString {
    type Value = Option<String>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string, number, boolean, or null")
    }
    fn visit_none<E>(self) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(None)
    }
    fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(OptStringValue).map(Some)
    }
}

struct OptStringValue;

impl<'de> serde::de::Visitor<'de> for OptStringValue {
    type Value = String;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string, number, or boolean")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(v.to_string())
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(v)
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(v.to_string())
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(v.to_string())
    }
    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Ok(v.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerant_string_parses_all_json_shapes() {
        #[derive(Deserialize, Debug)]
        struct Probe {
            #[serde(deserialize_with = "opt_string")]
            v: Option<String>,
        }
        let parse = |raw: &str| {
            serde_json::from_str::<Probe>(&format!("{{\"v\": {raw}}}"))
                .unwrap()
                .v
        };
        assert_eq!(parse("\"abc\""), Some("abc".to_string()));
        assert_eq!(parse("123"), Some("123".to_string()));
        assert_eq!(parse("null"), None);
    }

    #[test]
    fn niri_output_parses_real_session_json() {
        let raw = r#"{
            "name": "HDMI-A-1", "make": "HP Inc.", "model": "HP Z27n G2",
            "serial": "6CM942133K",
            "physical_size": [600, 340],
            "modes": [{"width": 2560, "height": 1440, "refresh_rate": 59951, "is_preferred": true}],
            "current_mode": 0,
            "is_custom_mode": false,
            "vrr_supported": false,
            "vrr_enabled": false,
            "logical": {"x": 1920, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "transform": "Normal"}
        }"#;
        let info: NiriOutput = serde_json::from_str(raw).unwrap();
        assert!(info.modes[0].is_preferred);
        assert_eq!(info.serial.as_deref(), Some("6CM942133K"));
        assert_eq!(info.current_mode, Some(0));
        assert!(info.logical.is_some());
    }

    #[test]
    fn disabled_output_has_null_logical() {
        let raw = r#"{
            "name": "HDMI-A-1",
            "modes": [{"width": 2560, "height": 1440, "refresh_rate": 59951, "is_preferred": true}],
            "current_mode": null,
            "logical": null
        }"#;
        let info: NiriOutput = serde_json::from_str(raw).unwrap();
        assert!(info.logical.is_none());
        assert!(info.current_mode.is_none());
    }
}
