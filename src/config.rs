use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_true")]
    pub enable_super_key: bool,
    #[serde(default = "default_true")]
    pub enable_hot_corner: bool,
    #[serde(default = "default_hot_corner_size")]
    pub hot_corner_size_px: i32,
    #[serde(default = "default_anim_ms")]
    pub animation_duration_ms: u32,
    #[serde(default = "default_true")]
    pub show_workspace_strip: bool,
    #[serde(default = "default_true")]
    pub show_dock: bool,
    #[serde(default = "default_true")]
    pub ignore_fullscreen_hot_corner: bool,
    #[serde(default = "default_accent")]
    pub accent_hex: String,
}

fn default_true() -> bool {
    true
}
fn default_hot_corner_size() -> i32 {
    8
}
fn default_anim_ms() -> u32 {
    210
}
fn default_accent() -> String {
    "#3584E4".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enable_super_key: true,
            enable_hot_corner: true,
            hot_corner_size_px: default_hot_corner_size(),
            animation_duration_ms: default_anim_ms(),
            show_workspace_strip: true,
            show_dock: true,
            ignore_fullscreen_hot_corner: true,
            accent_hex: default_accent(),
        }
    }
}

impl Config {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("win-overview").join("config.toml"))
    }

    pub fn load_or_create() -> Self {
        if let Some(path) = Self::config_path() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(cfg) = toml::from_str::<Config>(&content) {
                    return cfg;
                }
            }
            let cfg = Self::default();
            let _ = cfg.save();
            cfg
        } else {
            Self::default()
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        if let Some(path) = Self::config_path() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Ok(serialized) = toml::to_string_pretty(self) {
                fs::write(path, serialized)?;
            }
        }
        Ok(())
    }

    pub fn accent_rgb(&self) -> (f32, f32, f32) {
        let hex = self.accent_hex.trim_start_matches('#');
        if hex.len() == 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..2], 16),
                u8::from_str_radix(&hex[2..4], 16),
                u8::from_str_radix(&hex[4..6], 16),
            ) {
                return (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            }
        }
        // GNOME Adwaita Blue (#3584E4)
        (0.208, 0.518, 0.894)
    }
}
