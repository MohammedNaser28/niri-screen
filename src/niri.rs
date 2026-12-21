//! Niri runtime backend: communication with a running Niri compositor.
//!
//! [`NiriBackend`] is the seam every frontend (TUI now, CLI later) uses.
//! [`RealNiriBackend`] shells out to `niri msg`; [`MockNiriBackend`] serves
//! canned domain state for tests. Raw JSON shapes live in [`crate::types`];
//! everything crossing this boundary is converted to [`crate::domain`].

use std::io;
use std::process::{Command, Output as ProcessOutput};

use anyhow::{Context, Result};

use crate::domain::{
    sort_outputs, MilliHz, Mode, Output, OutputName, OutputUpdate, Position, Scale, Transform,
};
use crate::types::{NiriMode, NiriOutput, NiriOutputs};

/// One runtime mutation. Used in command mapping, mock recording, and errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeOp {
    Mode,
    Scale,
    Position,
    Transform,
    Enabled,
}

impl RuntimeOp {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeOp::Mode => "mode",
            RuntimeOp::Scale => "scale",
            RuntimeOp::Position => "position",
            RuntimeOp::Transform => "transform",
            RuntimeOp::Enabled => "enabled",
        }
    }
}

/// Recorded runtime mutation for tests.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeCall {
    SetMode {
        output: String,
        mode: Mode,
    },
    SetScale {
        output: String,
        scale: Scale,
    },
    SetPosition {
        output: String,
        position: Position,
    },
    SetTransform {
        output: String,
        transform: Transform,
    },
    SetEnabled {
        output: String,
        enabled: bool,
    },
    Reload,
}

/// Label of a runtime field that was successfully applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedOp {
    pub operation: RuntimeOp,
    pub requested: String,
}

/// Successful (possibly empty) live apply. Partial failures use
/// [`RuntimeApplyError`] instead of this type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeApplyReport {
    pub applied: Vec<AppliedOp>,
}

/// Live update stopped after a Niri command failed. Earlier commands in the
/// same update may already have taken effect; Niri has no transaction.
#[derive(Debug)]
pub struct RuntimeApplyError {
    pub output: String,
    pub applied: Vec<AppliedOp>,
    pub operation: RuntimeOp,
    pub requested: String,
    pub niri_error: String,
}

impl std::fmt::Display for RuntimeApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Failed to apply output update for {}.", self.output)?;
        if self.applied.is_empty() {
            writeln!(f, "Applied: (none)")?;
        } else {
            writeln!(f, "Applied:")?;
            for op in &self.applied {
                writeln!(f, "  {}: {}", op.operation.as_str(), op.requested)?;
            }
        }
        writeln!(
            f,
            "Failed:\n  {}: {} ({})",
            self.operation.as_str(),
            self.requested,
            self.niri_error
        )?;
        write!(f, "The runtime state was refreshed.")
    }
}

impl std::error::Error for RuntimeApplyError {}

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

    fn set_output_mode(&self, output: &str, mode: &Mode) -> Result<()>;
    fn set_output_scale(&self, output: &str, scale: Scale) -> Result<()>;
    fn set_output_position(&self, output: &str, position: Position) -> Result<()>;
    fn set_output_transform(&self, output: &str, transform: Transform) -> Result<()>;
    fn set_output_enabled(&self, output: &str, enabled: bool) -> Result<()>;
}

/// Apply a sparse [`crate::domain::OutputUpdate`] as sequential `niri msg output`
/// commands. Not transactional: a later failure leaves earlier fields applied.
///
/// Order: enabled, then (if the output is not being turned off) mode, scale,
/// transform, position. Verified against `niri msg output --help`.
pub fn apply_output_update(
    backend: &dyn NiriBackend,
    output: &str,
    update: &OutputUpdate,
) -> Result<RuntimeApplyReport, RuntimeApplyError> {
    let mut applied = Vec::new();
    let mut turning_off = false;

    if let Some(enabled) = update.enabled {
        let requested = if enabled { "on" } else { "off" };
        match backend.set_output_enabled(output, enabled) {
            Ok(()) => applied.push(AppliedOp {
                operation: RuntimeOp::Enabled,
                requested: requested.to_string(),
            }),
            Err(e) => {
                return Err(RuntimeApplyError {
                    output: output.to_string(),
                    applied,
                    operation: RuntimeOp::Enabled,
                    requested: requested.to_string(),
                    niri_error: format!("{e:#}"),
                });
            }
        }
        turning_off = !enabled;
    }

    if turning_off {
        return Ok(RuntimeApplyReport { applied });
    }

    if let Some(mode) = update.mode {
        let requested = mode.config_string();
        match backend.set_output_mode(output, &mode) {
            Ok(()) => applied.push(AppliedOp {
                operation: RuntimeOp::Mode,
                requested: requested.clone(),
            }),
            Err(e) => {
                return Err(RuntimeApplyError {
                    output: output.to_string(),
                    applied,
                    operation: RuntimeOp::Mode,
                    requested,
                    niri_error: format!("{e:#}"),
                });
            }
        }
    }

    if let Some(scale) = update.scale {
        let requested = live_scale_arg(scale);
        match backend.set_output_scale(output, scale) {
            Ok(()) => applied.push(AppliedOp {
                operation: RuntimeOp::Scale,
                requested: requested.clone(),
            }),
            Err(e) => {
                return Err(RuntimeApplyError {
                    output: output.to_string(),
                    applied,
                    operation: RuntimeOp::Scale,
                    requested,
                    niri_error: format!("{e:#}"),
                });
            }
        }
    }

    if let Some(transform) = update.transform {
        let requested = transform.as_live_str().to_string();
        match backend.set_output_transform(output, transform) {
            Ok(()) => applied.push(AppliedOp {
                operation: RuntimeOp::Transform,
                requested: requested.clone(),
            }),
            Err(e) => {
                return Err(RuntimeApplyError {
                    output: output.to_string(),
                    applied,
                    operation: RuntimeOp::Transform,
                    requested,
                    niri_error: format!("{e:#}"),
                });
            }
        }
    }

    if let Some(position) = update.position {
        let requested = format!("{},{}", position.x, position.y);
        match backend.set_output_position(output, position) {
            Ok(()) => applied.push(AppliedOp {
                operation: RuntimeOp::Position,
                requested: requested.clone(),
            }),
            Err(e) => {
                return Err(RuntimeApplyError {
                    output: output.to_string(),
                    applied,
                    operation: RuntimeOp::Position,
                    requested,
                    niri_error: format!("{e:#}"),
                });
            }
        }
    }

    Ok(RuntimeApplyReport { applied })
}

/// Scale argument for `niri msg output <out> scale <SCALE>`.
pub fn live_scale_arg(scale: Scale) -> String {
    scale.0.to_string()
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

    fn set_output_mode(&self, output: &str, mode: &Mode) -> Result<()> {
        let requested = mode.config_string();
        self.run_output(
            output,
            RuntimeOp::Mode,
            &requested,
            &["mode".to_string(), requested.clone()],
        )
    }

    fn set_output_scale(&self, output: &str, scale: Scale) -> Result<()> {
        let requested = live_scale_arg(scale);
        self.run_output(
            output,
            RuntimeOp::Scale,
            &requested,
            &["scale".to_string(), requested.clone()],
        )
    }

    fn set_output_position(&self, output: &str, position: Position) -> Result<()> {
        let requested = format!("{},{}", position.x, position.y);
        self.run_output(
            output,
            RuntimeOp::Position,
            &requested,
            &[
                "position".to_string(),
                "set".to_string(),
                "--".to_string(),
                position.x.to_string(),
                position.y.to_string(),
            ],
        )
    }

    fn set_output_transform(&self, output: &str, transform: Transform) -> Result<()> {
        let requested = transform.as_live_str().to_string();
        self.run_output(
            output,
            RuntimeOp::Transform,
            &requested,
            &["transform".to_string(), requested.clone()],
        )
    }

    fn set_output_enabled(&self, output: &str, enabled: bool) -> Result<()> {
        let action = if enabled { "on" } else { "off" };
        self.run_output(output, RuntimeOp::Enabled, action, &[action.to_string()])
    }
}

impl RealNiriBackend {
    fn run_output(
        &self,
        output: &str,
        op: RuntimeOp,
        requested: &str,
        action_args: &[String],
    ) -> Result<()> {
        let mut args = vec!["msg".to_string(), "output".to_string(), output.to_string()];
        args.extend(action_args.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let context = format!(
            "output={output} operation={} requested={requested}",
            op.as_str()
        );
        self.run_msg(&refs, &context)?;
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

/// Test backend: canned outputs, recorded runtime ops, optional injected
/// failures. Deliberately not a simulator.
#[derive(Clone, Debug)]
pub struct MockNiriBackend {
    state: std::rc::Rc<std::cell::RefCell<MockState>>,
}

#[derive(Debug)]
struct MockState {
    outputs: Vec<Output>,
    focused: Option<String>,
    reloads: usize,
    calls: Vec<RuntimeCall>,
    fail_on: Option<RuntimeOp>,
    fail_reload: bool,
    outputs_calls: usize,
    fail_outputs_on_call: Option<usize>,
}

impl Default for MockNiriBackend {
    fn default() -> Self {
        Self::new(vec![])
    }
}

impl MockNiriBackend {
    pub fn new(outputs: Vec<Output>) -> Self {
        Self {
            state: std::rc::Rc::new(std::cell::RefCell::new(MockState {
                outputs,
                focused: None,
                reloads: 0,
                calls: Vec::new(),
                fail_on: None,
                fail_reload: false,
                outputs_calls: 0,
                fail_outputs_on_call: None,
            })),
        }
    }

    pub fn with_focused(self, name: &str) -> Self {
        self.state.borrow_mut().focused = Some(name.to_string());
        self
    }

    pub fn set_focused(&self, name: Option<&str>) {
        self.state.borrow_mut().focused = name.map(str::to_string);
    }

    pub fn fail_on(self, op: RuntimeOp) -> Self {
        self.state.borrow_mut().fail_on = Some(op);
        self
    }

    pub fn fail_reload(self) -> Self {
        self.state.borrow_mut().fail_reload = true;
        self
    }

    pub fn fail_outputs_on_call(self, n: usize) -> Self {
        self.state.borrow_mut().fail_outputs_on_call = Some(n);
        self
    }

    pub fn reload_count(&self) -> usize {
        self.state.borrow().reloads
    }

    pub fn calls(&self) -> Vec<RuntimeCall> {
        self.state.borrow().calls.clone()
    }

    fn maybe_fail(&self, op: RuntimeOp, detail: &str) -> Result<()> {
        if self.state.borrow().fail_on == Some(op) {
            anyhow::bail!("mock failure: {detail}");
        }
        Ok(())
    }

    fn output_mut<R>(&self, name: &str, f: impl FnOnce(&mut Output) -> R) -> Result<R> {
        let mut state = self.state.borrow_mut();
        let out = state
            .outputs
            .iter_mut()
            .find(|o| o.name.as_str() == name)
            .with_context(|| format!("mock has no output {name}"))?;
        Ok(f(out))
    }
}

impl NiriBackend for MockNiriBackend {
    fn outputs(&self) -> Result<Vec<Output>> {
        let mut state = self.state.borrow_mut();
        state.outputs_calls += 1;
        if state.fail_outputs_on_call == Some(state.outputs_calls) {
            anyhow::bail!("mock failure: outputs");
        }
        let mut outputs = state.outputs.clone();
        sort_outputs(&mut outputs);
        Ok(outputs)
    }

    fn focused_output(&self) -> Result<Option<String>> {
        Ok(self.state.borrow().focused.clone())
    }

    fn reload_config(&self) -> Result<()> {
        let mut state = self.state.borrow_mut();
        state.calls.push(RuntimeCall::Reload);
        if state.fail_reload {
            anyhow::bail!("mock failure: reload");
        }
        state.reloads += 1;
        Ok(())
    }

    fn set_output_mode(&self, output: &str, mode: &Mode) -> Result<()> {
        self.maybe_fail(RuntimeOp::Mode, &format!("mode {output}"))?;
        self.output_mut(output, |o| {
            o.current = Some(*mode);
        })?;
        self.state.borrow_mut().calls.push(RuntimeCall::SetMode {
            output: output.to_string(),
            mode: *mode,
        });
        Ok(())
    }

    fn set_output_scale(&self, output: &str, scale: Scale) -> Result<()> {
        self.maybe_fail(RuntimeOp::Scale, &format!("scale {output}"))?;
        self.output_mut(output, |o| {
            o.scale = scale;
        })?;
        self.state.borrow_mut().calls.push(RuntimeCall::SetScale {
            output: output.to_string(),
            scale,
        });
        Ok(())
    }

    fn set_output_position(&self, output: &str, position: Position) -> Result<()> {
        self.maybe_fail(RuntimeOp::Position, &format!("position {output}"))?;
        self.output_mut(output, |o| {
            o.position = position;
        })?;
        self.state
            .borrow_mut()
            .calls
            .push(RuntimeCall::SetPosition {
                output: output.to_string(),
                position,
            });
        Ok(())
    }

    fn set_output_transform(&self, output: &str, transform: Transform) -> Result<()> {
        self.maybe_fail(RuntimeOp::Transform, &format!("transform {output}"))?;
        self.output_mut(output, |o| {
            o.transform = transform;
        })?;
        self.state
            .borrow_mut()
            .calls
            .push(RuntimeCall::SetTransform {
                output: output.to_string(),
                transform,
            });
        Ok(())
    }

    fn set_output_enabled(&self, output: &str, enabled: bool) -> Result<()> {
        self.maybe_fail(RuntimeOp::Enabled, &format!("enabled {output}"))?;
        self.output_mut(output, |o| {
            o.enabled = enabled;
            if !enabled {
                o.current = None;
            }
        })?;
        self.state.borrow_mut().calls.push(RuntimeCall::SetEnabled {
            output: output.to_string(),
            enabled,
        });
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

    #[test]
    fn live_mode_string_uses_three_decimal_milli_hz() {
        let mode = Mode {
            width: 2560,
            height: 1440,
            refresh: MilliHz(143981),
            preferred: false,
        };
        assert_eq!(mode.config_string(), "2560x1440@143.981");
        assert_eq!(live_scale_arg(Scale(1.25)), "1.25");
        assert_eq!(live_scale_arg(Scale(1.0)), "1");
    }

    #[test]
    fn real_backend_builds_verified_output_commands() {
        use std::sync::{Arc, Mutex};
        let log: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        let backend = RealNiriBackend::with_runner(move |args| {
            log2.lock()
                .unwrap()
                .push(args.iter().map(|s| (*s).to_string()).collect());
            use std::os::unix::process::ExitStatusExt;
            Ok(ProcessOutput {
                status: std::process::ExitStatus::from_raw(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        });
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        backend.set_output_mode("eDP-1", &mode).unwrap();
        backend.set_output_scale("eDP-1", Scale(1.25)).unwrap();
        backend
            .set_output_position("eDP-1", Position { x: 100, y: 200 })
            .unwrap();
        backend
            .set_output_transform("eDP-1", Transform::Flipped90)
            .unwrap();
        backend.set_output_enabled("HDMI-A-1", false).unwrap();
        backend.set_output_enabled("HDMI-A-1", true).unwrap();
        let cmds = log.lock().unwrap().clone();
        assert_eq!(
            cmds,
            vec![
                vec!["msg", "output", "eDP-1", "mode", "1920x1080@144.000"],
                vec!["msg", "output", "eDP-1", "scale", "1.25"],
                vec!["msg", "output", "eDP-1", "position", "set", "--", "100", "200",],
                vec!["msg", "output", "eDP-1", "transform", "flipped-90"],
                vec!["msg", "output", "HDMI-A-1", "off"],
                vec!["msg", "output", "HDMI-A-1", "on"],
            ]
        );
    }

    #[test]
    fn real_backend_position_args_include_separator_for_positive_and_negative_coords() {
        use std::sync::{Arc, Mutex};
        let log: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        let backend = RealNiriBackend::with_runner(move |args| {
            log2.lock()
                .unwrap()
                .push(args.iter().map(|s| (*s).to_string()).collect());
            use std::os::unix::process::ExitStatusExt;
            Ok(ProcessOutput {
                status: std::process::ExitStatus::from_raw(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        });
        backend
            .set_output_position("HDMI-A-1", Position { x: 2560, y: 0 })
            .unwrap();
        backend
            .set_output_position("eDP-1", Position { x: -1920, y: -180 })
            .unwrap();
        let cmds = log.lock().unwrap().clone();
        assert_eq!(
            cmds,
            vec![
                vec!["msg", "output", "HDMI-A-1", "position", "set", "--", "2560", "0",],
                vec!["msg", "output", "eDP-1", "position", "set", "--", "-1920", "-180",],
            ]
        );
    }

    #[test]
    fn mutation_error_names_output_operation_and_stderr() {
        let backend = RealNiriBackend::with_runner(failing_runner());
        let err = backend.set_output_scale("DP-1", Scale(1.25)).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("output=DP-1"), "got: {msg}");
        assert!(msg.contains("operation=scale"), "got: {msg}");
        assert!(msg.contains("requested=1.25"), "got: {msg}");
        assert!(msg.contains("niri is not running"), "got: {msg}");
    }

    fn mock_laptop() -> MockNiriBackend {
        MockNiriBackend::new(parse_outputs_json(OUTPUTS_JSON).unwrap())
    }

    #[test]
    fn apply_empty_update_is_noop() {
        let backend = mock_laptop();
        let report =
            apply_output_update(&backend, "eDP-1", &crate::domain::OutputUpdate::default())
                .unwrap();
        assert!(report.applied.is_empty());
        assert!(backend.calls().is_empty());
    }

    #[test]
    fn apply_single_and_multi_field_updates() {
        let backend = mock_laptop();
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(60002),
            preferred: false,
        };
        let single = crate::domain::OutputUpdate {
            scale: Some(Scale(1.25)),
            ..Default::default()
        };
        apply_output_update(&backend, "eDP-1", &single).unwrap();
        assert_eq!(
            backend.calls(),
            vec![RuntimeCall::SetScale {
                output: "eDP-1".into(),
                scale: Scale(1.25)
            }]
        );

        let backend = mock_laptop();
        let multi = crate::domain::OutputUpdate {
            mode: Some(mode),
            scale: Some(Scale(1.5)),
            position: Some(Position { x: 10, y: 20 }),
            transform: Some(Transform::R90),
            enabled: Some(true),
        };
        let report = apply_output_update(&backend, "eDP-1", &multi).unwrap();
        assert_eq!(report.applied.len(), 5);
        assert_eq!(
            backend
                .calls()
                .iter()
                .map(|c| match c {
                    RuntimeCall::SetEnabled { .. } => "enabled",
                    RuntimeCall::SetMode { .. } => "mode",
                    RuntimeCall::SetScale { .. } => "scale",
                    RuntimeCall::SetTransform { .. } => "transform",
                    RuntimeCall::SetPosition { .. } => "position",
                    RuntimeCall::Reload => "reload",
                })
                .collect::<Vec<_>>(),
            vec!["enabled", "mode", "scale", "transform", "position"]
        );
    }

    #[test]
    fn apply_first_middle_last_failures_report_partial() {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        let update = crate::domain::OutputUpdate {
            mode: Some(mode),
            scale: Some(Scale(1.25)),
            position: Some(Position { x: 1, y: 2 }),
            ..Default::default()
        };

        let first = mock_laptop().fail_on(RuntimeOp::Mode);
        let err = apply_output_update(&first, "eDP-1", &update).unwrap_err();
        assert!(err.applied.is_empty());
        assert_eq!(err.operation, RuntimeOp::Mode);

        let middle = mock_laptop().fail_on(RuntimeOp::Scale);
        let err = apply_output_update(&middle, "eDP-1", &update).unwrap_err();
        assert_eq!(err.applied.len(), 1);
        assert_eq!(err.applied[0].operation, RuntimeOp::Mode);
        assert_eq!(err.operation, RuntimeOp::Scale);
        assert!(err.to_string().contains("Applied:"));
        assert!(err.to_string().contains("Failed:"));

        let last = mock_laptop().fail_on(RuntimeOp::Position);
        let err = apply_output_update(&last, "eDP-1", &update).unwrap_err();
        assert_eq!(err.applied.len(), 2);
        assert_eq!(err.operation, RuntimeOp::Position);
    }

    #[test]
    fn turning_off_skips_other_live_ops() {
        let backend = mock_laptop();
        let update = crate::domain::OutputUpdate {
            enabled: Some(false),
            scale: Some(Scale(2.0)),
            ..Default::default()
        };
        apply_output_update(&backend, "HDMI-A-1", &update).unwrap();
        assert_eq!(
            backend.calls(),
            vec![RuntimeCall::SetEnabled {
                output: "HDMI-A-1".into(),
                enabled: false
            }]
        );
    }

    #[test]
    fn smoke_live_scale_noop_if_niri_available() {
        let backend = RealNiriBackend::new();
        let Ok(outputs) = backend.outputs() else {
            return;
        };
        let Some(out) = outputs
            .iter()
            .find(|o| o.enabled && o.name.as_str() == "eDP-1")
        else {
            return;
        };
        backend
            .set_output_scale(out.name.as_str(), out.scale)
            .expect("re-applying current scale must succeed");
        let after = backend.outputs().expect("refresh after live scale");
        let again = after
            .iter()
            .find(|o| o.name.as_str() == out.name.as_str())
            .unwrap();
        assert_eq!(again.scale, out.scale);
    }
}
