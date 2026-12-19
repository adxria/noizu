//! Persistent settings (`%APPDATA%\noizu\settings.json`).

use crate::params::{Params, Preset};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub volume: f32,
    pub playing: bool,
    pub params: Params,
    pub preset_id: Option<String>,
    pub user_presets: Vec<Preset>,
}

impl Default for Settings {
    fn default() -> Self {
        let first = crate::params::builtins().remove(0);
        Self { volume: 0.35, playing: true, params: first.params, preset_id: Some(first.id), user_presets: vec![] }
    }
}

pub fn dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    base.unwrap_or_else(std::env::temp_dir).join("noizu")
}

fn path() -> PathBuf {
    dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let mut s: Settings =
            std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.volume = if s.volume.is_finite() { s.volume.clamp(0.0, 1.0) } else { 0.35 };
        s.params = s.params.sanitised();
        for p in &mut s.user_presets {
            p.builtin = false;
            p.params = p.params.sanitised();
        }
        s
    }

    /// Write atomically: temp file, then rename over the old one.
    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let tmp = path().with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path())
    }
}
