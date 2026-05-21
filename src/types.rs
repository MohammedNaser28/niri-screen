#![allow(dead_code)]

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
    pub transform: String,
}

impl OutputSettings {
    pub fn from_output(info: &OutputInfo) -> Self {
        Self {
            enable: info.logical.width > 0,
            mode_index: info.current_mode,
            scale: info.logical.scale,
            x: info.logical.x,
            y: info.logical.y,
            transform: info.logical.transform.clone(),
        }
    }
}

pub const TRANSFORMS: &[&str] = &["Normal", "90", "180", "270", "Flipped", "Flipped90", "Flipped180", "Flipped270"];
