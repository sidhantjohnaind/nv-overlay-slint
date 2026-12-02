#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub enabled: bool,
    pub preset: i32, // 0: Basic, 1: Advanced, 2: Bandwidth/Stream, 3: FPS Only
    pub monitor: usize,
    pub position: i32, // 0: Top-Right, 1: Top-Left, 2: Bottom-Right, 3: Bottom-Left
    pub refresh_interval_ms: u64,
    pub gpu_backend: String,
    pub gpu_index: u32,
    pub enable_mangohud_pipe: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            preset: 0,
            monitor: 0,
            position: 0,
            refresh_interval_ms: 1000,
            gpu_backend: "auto".to_string(),
            gpu_index: 0,
            enable_mangohud_pipe: true,
        }
    }
}

impl AppConfig {
    fn state_file_path() -> Option<PathBuf> {
        #[cfg(target_family = "unix")]
        {
            if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
                if !xdg.is_empty() {
                    return Some(PathBuf::from(xdg).join("nv-overlay-slint").join("state.conf"));
                }
            }
            if let Ok(home) = std::env::var("HOME") {
                if !home.is_empty() {
                    return Some(
                        PathBuf::from(home)
                            .join(".config")
                            .join("nv-overlay-slint")
                            .join("state.conf"),
                    );
                }
            }
            None
        }
        #[cfg(target_family = "windows")]
        {
            std::env::var("APPDATA")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|app| PathBuf::from(app).join("nv-overlay-slint").join("state.conf"))
        }
    }

    pub fn load() -> Self {
        let mut cfg = Self::default();
        let Some(path) = Self::state_file_path() else {
            return cfg;
        };
        let Ok(contents) = fs::read_to_string(&path) else {
            return cfg;
        };

        for line in contents.lines() {
            if let Some((k, v)) = line.trim().split_once('=') {
                match k.trim() {
                    "preset" => {
                        if let Ok(val) = v.trim().parse::<i32>() {
                            cfg.preset = val.clamp(0, 3);
                        }
                    }
                    "monitor" => {
                        if let Ok(val) = v.trim().parse::<usize>() {
                            cfg.monitor = val;
                        }
                    }
                    "position" => {
                        if let Ok(val) = v.trim().parse::<i32>() {
                            cfg.position = val.clamp(0, 3);
                        }
                    }
                    _ => {}
                }
            }
        }
        log::info!(
            "Loaded saved state: preset={}, monitor={}, position={}",
            cfg.preset,
            cfg.monitor,
            cfg.position
        );
        cfg
    }

    pub fn save_state(preset: i32, monitor: usize, position: i32) {
        let Some(path) = Self::state_file_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let body = format!(
            "preset={}\nmonitor={}\nposition={}\n",
            preset.clamp(0, 3),
            monitor,
            position.clamp(0, 3)
        );
        if let Err(e) = fs::write(&path, body) {
            log::warn!("Failed to save state to {:?}: {}", path, e);
        }
    }
}
