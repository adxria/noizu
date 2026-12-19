//! Messages between the tray engine and the settings window.
//!
//! The two run as separate processes so the window can be closed completely
//! (freeing its GPU context and memory) while the engine keeps playing. They
//! talk over a loopback TCP socket, one JSON object per line.

use crate::params::{Params, Preset};
use serde::{Deserialize, Serialize};

/// Fixed loopback port. Also acts as the single-instance lock: a second
/// launch connects here, asks the running engine to show its window, and exits.
pub const PORT: u16 = 47_392;
pub const APP_TAG: &str = "noizu";

/// Window/second-instance → engine.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    SetParams {
        params: Params,
    },
    SetVolume {
        volume: f32,
    },
    SetPlaying {
        playing: bool,
    },
    TogglePlaying,
    LoadPreset {
        id: String,
    },
    /// Save the current sound as a new user preset.
    SavePreset {
        name: String,
    },
    DeletePreset {
        id: String,
    },
    /// Re-apply the current preset's stored settings.
    RevertPreset,
    SetAutostart {
        enabled: bool,
    },
    ShowUi,
    Quit,
}

/// Engine → window.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Hello {
        app: String,
        version: String,
    },
    State(State),
    /// Bring the window to the front.
    Focus,
    /// The engine is shutting down; close the window.
    Quit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub volume: f32,
    pub playing: bool,
    pub params: Params,
    pub preset_id: Option<String>,
    /// Current params differ from the selected preset's.
    pub modified: bool,
    pub presets: Vec<Preset>,
    pub autostart: bool,
    pub audio_ok: bool,
    pub device: Option<String>,
}
