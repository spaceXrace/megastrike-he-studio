//! Persistent user preferences (stock firmware path, Polar Aim game & sensitivity).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub stock_bin_path: Option<String>,
    #[serde(default = "default_game")]
    pub game_name: String,
    #[serde(default = "default_sens")]
    pub in_game_sens: f64,
    #[serde(default = "default_fov")]
    pub fov_deg: f64,
    #[serde(default = "default_dpi")]
    pub manual_dpi: u16,
}

fn default_game() -> String {
    "Valorant".to_string()
}
fn default_sens() -> f64 {
    0.26
}
fn default_fov() -> f64 {
    103.0
}
fn default_dpi() -> u16 {
    1600
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            stock_bin_path: None,
            game_name: default_game(),
            in_game_sens: default_sens(),
            fov_deg: default_fov(),
            manual_dpi: default_dpi(),
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("megastrike-he-studio")
        .join("app_config.json")
}

impl AppConfig {
    pub fn load() -> Self {
        let p = config_path();
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = config_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, json);
        }
    }
}
