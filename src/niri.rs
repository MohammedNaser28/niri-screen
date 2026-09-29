//! Niri runtime backend: communication with a running Niri compositor.
//!
//! [`NiriBackend`] is the seam every frontend (TUI now, CLI later) uses.
//! [`RealNiriBackend`] shells out to `niri msg`; [`MockNiriBackend`] serves
//! canned domain state for tests. Raw JSON shapes live in [`crate::types`];
//! everything crossing this boundary is converted to [`crate::domain`].

use std::cell::Cell;
use std::io;
use std::process::{Command, Output as ProcessOutput};

use anyhow::{Context, Result};

use crate::domain::{sort_outputs, MilliHz, Mode, Output, OutputName, Position, Scale, Transform};
use crate::types::{NiriMode, NiriOutput, NiriOutputs};

/// Niri runtime operations. Synchronous: this is a small local tool with no
/// need for an async runtime.
pub trait NiriBackend: std::fmt::Debug {
    /// Currently connected outputs, in deterministic domain order.
    fn outputs(&self) -> Result<Vec<Output>>;
    /// Name of the focused output, if any. A missing focus is valid state,
    /// not an error.
    fn focused_output(&self) -> Result<Option<String>>;
    /// Ask Niri to reload its configuration file.
    fn reload_config(&self) -> Result<()>;
}

/// Command-execution seam: the real runner spawns `niri msg`, tests inject a
/// stub. Arguments exclude the executable itself.
type Runner = Box<dyn Fn(&[&str]) -> io::Result<ProcessOutput> + Send + Sync>;

fn real_runner(args: &[&str]) -> io::Result<ProcessOutput> {
    Command::new("niri").args(args).output()
}

/// Niri backend that invokes `niri msg` in a running session.
pub struct RealNiriBackend {
    runner: Runner,
}

impl std::fmt::Debug for RealNiriBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealNiriBackend").finish_non_exhaustive()
    }
}

impl RealNiriBackend {
    pub fn new() -> Self {
        Self {
            runner: Box::new(real_runner),
        }
    }

    /// Backend with a stubbed command runner (tests, demos).
    pub fn with_runner(
        runner: impl Fn(&[&str]) -> io::Result<ProcessOutput> + Send + Sync + 'static,
    ) -> Self {
        Self {
            runner: Box::new(runner),
        }
    }

    fn run_msg(&self, args: &[&str], context: &str) -> Result<Vec<u8>> {
        let output = (self.runner)(args)
            .with_context(|| format!("failed to execute niri {}", args.join(" ")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("{context}: {}", stderr.trim());
        }
        Ok(output.stdout)
    }
}

impl Default for RealNiriBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NiriBackend for RealNiriBackend {
    fn outputs(&self) -> Result<Vec<Output>> {
        let stdout = self.run_msg(&["msg", "--json", "outputs"], "niri msg outputs failed")?;
        let text = String::from_utf8_lossy(&stdout);
        parse_outputs_json(&text)
    }

    fn focused_output(&self) -> Result<Option<String>> {
        let stdout = self.run_msg(
            &["msg", "--json", "focused-output"],
            "niri focused-output failed",
        )?;
        let text = String::from_utf8_lossy(&stdout);
        parse_focused_json(&text)
    }

    fn reload_config(&self) -> Result<()> {
        self.run_msg(
            &["msg", "action", "load-config-file"],
            "niri load-config-file failed",
        )?;
        Ok(())
    }
}

/// Parse `niri msg --json outputs` into ordered domain outputs.
pub fn parse_outputs_json(text: &str) -> Result<Vec<Output>> {
    let parsed: NiriOutputs =
        serde_json::from_str(text).context("failed to parse niri outputs JSON")?;
    let mut outputs: Vec<Output> = parsed
        .outputs
        .iter()
        .map(|(key, info)| Output::from_ipc(key, info))
        .collect();
    sort_outputs(&mut outputs);
    Ok(outputs)
}

/// Parse `niri msg --json focused-output`: a full output object, or
/// null/empty when nothing is focused.
pub fn parse_focused_json(text: &str) -> Result<Option<String>> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(None);
    }
    let info: NiriOutput =
        serde_json::from_str(trimmed).context("failed to parse niri focused-output JSON")?;
    Ok(Some(info.name.clone()))
}

impl Output {
    /// Convert one IPC output into domain state. Infallible by design:
    /// unknown transforms fall back to `Normal`, out-of-range mode indexes
    /// yield `current: None`. Runtime data must not panic the application.
    pub fn from_ipc(key: &str, info: &NiriOutput) -> Self {
        let modes: Vec<Mode> = info.modes.iter().map(Mode::from_ipc).collect();
        let current = info
            .current_mode
            .and_then(|i| info.modes.get(i))
            .map(Mode::from_ipc);
        let name = if info.name.is_empty() {
            key.to_string()
        } else {
            info.name.clone()
        };
        let (enabled, position, scale, transform) = match &info.logical {
            Some(logical) => (
                true,
                Position {
                    x: logical.x,
                    y: logical.y,
                },
                Scale(logical.scale),
                Transform::from_ipc(&logical.transform).unwrap_or_default(),
            ),
            None => (
                false,
                Position { x: 0, y: 0 },
                Scale(1.0),
                Transform::Normal,
            ),
        };
        Output {
            name: OutputName::from(name),
            enabled,
            modes,
            current,
            position,
            scale,
            transform,
            make: info.make.clone(),
            model: info.model.clone(),
        }
    }
}

impl Mode {
    fn from_ipc(info: &NiriMode) -> Self {
        Mode {
            width: info.width,
            height: info.height,
            refresh: MilliHz(info.refresh_rate),
            preferred: info.is_preferred,
        }
    }
}

/// Test backend: canned outputs, canned focus, reload counter. Deliberately
/// not a simulator: it serves fixed state and records `reload_config` calls.
#[derive(Debug, Default)]
pub struct MockNiriBackend {
    outputs: Vec<Output>,
    focused: Option<String>,
    reloads: Cell<usize>,
}

impl MockNiriBackend {
    pub fn new(outputs: Vec<Output>) -> Self {
        Self {
            outputs,
            focused: None,
            reloads: Cell::new(0),
        }
    }

    pub fn with_focused(mut self, name: &str) -> Self {
        self.focused = Some(name.to_string());
        self
    }

    pub fn set_focused(&mut self, name: Option<&str>) {
        self.focused = name.map(str::to_string);
    }

    pub fn reload_count(&self) -> usize {
        self.reloads.get()
    }
}

impl NiriBackend for MockNiriBackend {
    fn outputs(&self) -> Result<Vec<Output>> {
        let mut outputs = self.outputs.clone();
        sort_outputs(&mut outputs);
        Ok(outputs)
    }

    fn focused_output(&self) -> Result<Option<String>> {
        Ok(self.focused.clone())
    }

    fn reload_config(&self) -> Result<()> {
        self.reloads.set(self.reloads.get() + 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Position, Scale};

    /// Captured from a real session: HP 1440p + laptop 1080p144.
    const OUTPUTS_JSON: &str = r#"{
        "HDMI-A-1": {"name": "HDMI-A-1", "make": "HP Inc.", "model": "HP Z27n G2", "serial": "6CM942133K",
            "modes": [{"width": 2560, "height": 1440, "refresh_rate": 59951, "is_preferred": true},
                      {"width": 1920, "height": 1080, "refresh_rate": 60000, "is_preferred": false}],
            "current_mode": 0, "logical": {"x": 1920, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "transform": "Normal"}},
        "eDP-1": {"name": "eDP-1", "make": "Najing CEC Panda", "model": "0x004D", "serial": null,
            "modes": [{"width": 1920, "height": 1080, "refresh_rate": 144000, "is_preferred": true},
                      {"width": 1920, "height": 1080, "refresh_rate": 60002, "is_preferred": false}],
            "current_mode": 0, "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}
    }"#;

    const FOCUSED_JSON: &str = r#"{"name": "eDP-1", "make": "Najing CEC Panda", "model": "0x004D", "serial": null,
        "modes": [{"width": 1920, "height": 1080, "refresh_rate": 144000, "is_preferred": true}],
        "current_mode": 0, "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}"#;

    fn stub_runner(json: &'static str) -> impl Fn(&[&str]) -> io::Result<ProcessOutput> {
        move |_| {
            use std::os::unix::process::ExitStatusExt;
            Ok(ProcessOutput {
                status: std::process::ExitStatus::from_raw(0),
                stdout: json.as_bytes().to_vec(),
                stderr: Vec::new(),
            })
        }
    }

    fn failing_runner() -> impl Fn(&[&str]) -> io::Result<ProcessOutput> {
        |_| {
            use std::os::unix::process::ExitStatusExt;
            Ok(ProcessOutput {
                status: std::process::ExitStatus::from_raw(256),
                stdout: Vec::new(),
                stderr: b"niri is not running".to_vec(),
            })
        }
    }

    #[test]
    fn parses_real_outputs_into_ordered_domain_state() {
        let outputs = parse_outputs_json(OUTPUTS_JSON).unwrap();
        assert_eq!(outputs.len(), 2);
        // Deterministic order: row-major puts eDP-1 (x=0) before HDMI-A-1.
        assert_eq!(outputs[0].name.as_str(), "eDP-1");
        assert_eq!(outputs[1].name.as_str(), "HDMI-A-1");

        let laptop = &outputs[0];
        assert!(laptop.enabled);
        assert_eq!(laptop.modes.len(), 2);
        assert!(laptop.modes[0].preferred);
        assert!(!laptop.modes[1].preferred);
        assert_eq!(laptop.modes[0].refresh, MilliHz(144000));
        assert_eq!(laptop.current, Some(laptop.modes[0]));
        assert_eq!(laptop.position, Position { x: 0, y: 0 });
        assert_eq!(laptop.scale, Scale(1.0));
        assert_eq!(laptop.transform, Transform::Normal);
        assert_eq!(laptop.model.as_deref(), Some("0x004D"));
    }

    #[test]
    fn out_of_range_mode_index_yields_no_current() {
        let raw = OUTPUTS_JSON.replace("\"current_mode\": 0", "\"current_mode\": 99");
        let outputs = parse_outputs_json(&raw).unwrap();
        assert!(outputs.iter().all(|o| o.current.is_none()));
    }

    #[test]
    fn disabled_output_with_null_logical_is_not_enabled() {
        let raw = r#"{
            "HDMI-A-1": {"name": "HDMI-A-1",
                "modes": [{"width": 2560, "height": 1440, "refresh_rate": 59951, "is_preferred": true}],
                "current_mode": null, "logical": null}
        }"#;
        let outputs = parse_outputs_json(raw).unwrap();
        assert_eq!(outputs.len(), 1);
        assert!(!outputs[0].enabled);
        assert!(outputs[0].current.is_none());
        assert_eq!(outputs[0].position, Position { x: 0, y: 0 });
    }

    #[test]
    fn unknown_ipc_transform_falls_back_to_normal() {
        let raw = OUTPUTS_JSON.replace("\"transform\": \"Normal\"", "\"transform\": \"Sideways\"");
        let outputs = parse_outputs_json(&raw).unwrap();
        assert!(outputs.iter().all(|o| o.transform == Transform::Normal));
    }

    #[test]
    fn malformed_json_is_a_useful_error() {
        let err = parse_outputs_json("{nope").unwrap_err();
        assert!(err.to_string().contains("niri outputs JSON"));
    }

    #[test]
    fn focused_parses_name_and_null_means_none() {
        assert_eq!(
            parse_focused_json(FOCUSED_JSON).unwrap(),
            Some("eDP-1".to_string())
        );
        assert_eq!(parse_focused_json("null").unwrap(), None);
        assert_eq!(parse_focused_json("").unwrap(), None);
        assert_eq!(parse_focused_json("  \n").unwrap(), None);
    }

    #[test]
    fn backend_uses_runner_and_reports_stderr() {
        let backend = RealNiriBackend::with_runner(stub_runner(OUTPUTS_JSON));
        assert_eq!(backend.outputs().unwrap().len(), 2);

        let failing = RealNiriBackend::with_runner(failing_runner());
        let err = failing.outputs().unwrap_err();
        assert!(
            err.to_string().contains("niri is not running"),
            "got: {err:#}"
        );
    }

    #[test]
    fn reload_goes_through_runner() {
        let backend = RealNiriBackend::with_runner(stub_runner(""));
        backend.reload_config().unwrap();
        let failing = RealNiriBackend::with_runner(failing_runner());
        assert!(failing.reload_config().is_err());
    }

    #[test]
    fn mock_serves_sorted_state_and_counts_reloads() {
        let backend = MockNiriBackend::new(parse_outputs_json(OUTPUTS_JSON).unwrap())
            .with_focused("HDMI-A-1");
        assert_eq!(
            backend.focused_output().unwrap().as_deref(),
            Some("HDMI-A-1")
        );
        assert_eq!(backend.outputs().unwrap().len(), 2);
        assert_eq!(backend.reload_count(), 0);
        backend.reload_config().unwrap();
        assert_eq!(backend.reload_count(), 1);
    }

    #[test]
    fn focused_none_is_valid_mock_state() {
        let backend = MockNiriBackend::new(parse_outputs_json(OUTPUTS_JSON).unwrap());
        assert_eq!(backend.focused_output().unwrap(), None);
    }

    #[test]
    fn smoke_real_niri_session_if_available() {
        let backend = RealNiriBackend::new();
        let Ok(outputs) = backend.outputs() else {
            return;
        };
        assert!(
            !outputs.is_empty(),
            "niri reported zero outputs in a live session"
        );
        let focused = backend
            .focused_output()
            .expect("focused-output must not panic");
        if let Some(name) = &focused {
            assert!(
                outputs.iter().any(|o| o.name.as_str() == name),
                "focused {name} missing from outputs"
            );
        }
    }
}
