use std::collections::HashMap;
use std::process::Command;

use anyhow::{Context, Result};

use crate::types::OutputInfo;

pub fn fetch_outputs() -> Result<HashMap<String, OutputInfo>> {
    let output = Command::new("niri")
        .args(["msg", "--json", "outputs"])
        .output()
        .context("Failed to execute niri msg --json outputs")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("niri msg failed: {}", stderr.trim());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let map: HashMap<String, OutputInfo> = serde_json::from_str(&stdout)
        .context("Failed to parse niri JSON output")?;

    Ok(map)
}

pub fn reload_config() -> Result<()> {
    let status = Command::new("niri")
        .args(["msg", "action", "load-config-file"])
        .status()
        .context("Failed to execute niri msg action load-config-file")?;

    if !status.success() {
        anyhow::bail!("niri load-config-file failed with status: {}", status);
    }

    Ok(())
}
