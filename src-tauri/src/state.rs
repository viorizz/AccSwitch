//! Local state. Stores only non-secret account metadata (display names, number
//! bindings, ordering) and app settings. Zero credentials ever touch this store.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// UI language code (`src/locales/<code>.json`); empty until the first
    /// launch picks the OS language.
    #[serde(default)]
    pub language: String,
    /// Relaunch a client after swapping its session files.
    #[serde(default = "default_true")]
    pub relaunch_after_switch: bool,
    /// Reopen the client window minimised where possible.
    #[serde(default)]
    pub reopen_minimised: bool,
    /// Warn if a game is running before switching.
    #[serde(default = "default_true")]
    pub warn_if_game_running: bool,
    /// User-configurable key bindings (global show/hide + in-app keys).
    #[serde(default)]
    pub keybinds: Keybinds,
    /// Loopback (127.0.0.1) control API for external tools such as the
    /// Stream Deck plugin. Off by default.
    #[serde(default)]
    pub remote_control: RemoteControl,
}

/// Opt-in loopback control API. When enabled, AccSwitch listens on
/// 127.0.0.1 (port 0 = OS-chosen) and writes a discovery file with the
/// actual port + bearer token so trusted local tools can drive switches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteControl {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub port: u16,
}

/// User-configurable key bindings.
///
/// `show_hide` is an OS-level global hotkey (works when AccSwitch is in the
/// tray). `hide_window` and `quick_switch` are in-app keys handled by the
/// webview. Strings are stored in a normalized `"Mod+…+Key"` form, e.g.
/// `"Ctrl+Space"`, `"Escape"`, `"1"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keybinds {
    /// Global OS hotkey to surface / hide the panel.
    #[serde(default = "default_show_hide")]
    pub show_hide: String,
    /// In-app key that hides the window to the tray.
    #[serde(default = "default_hide_window")]
    pub hide_window: String,
    /// Starting digit (1–9) for quick-switch; slots run `quick_switch..=9`.
    #[serde(default = "default_quick_switch")]
    pub quick_switch: String,
}

fn default_true() -> bool {
    true
}

fn default_show_hide() -> String {
    String::from("Ctrl+Space")
}
fn default_hide_window() -> String {
    String::from("Escape")
}
fn default_quick_switch() -> String {
    String::from("1")
}

impl Default for Keybinds {
    fn default() -> Self {
        Self {
            show_hide: default_show_hide(),
            hide_window: default_hide_window(),
            quick_switch: default_quick_switch(),
        }
    }
}

impl Default for RemoteControl {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 0,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: String::new(),
            relaunch_after_switch: true,
            reopen_minimised: false,
            warn_if_game_running: true,
            keybinds: Keybinds::default(),
            remote_control: RemoteControl::default(),
        }
    }
}

/// The per-user app data directory: `%AppData%\AccSwitch`.
pub fn data_dir() -> PathBuf {
    let base = std::env::var("AppData").unwrap_or_else(|_| String::from("."));
    PathBuf::from(base).join("AccSwitch")
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

/// Load settings, falling back to defaults on any error.
pub fn load_settings() -> Settings {
    match fs::read(settings_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => Settings::default(),
    }
}

/// Persist settings to disk.
pub fn save_settings(s: &Settings) -> std::io::Result<()> {
    fs::create_dir_all(data_dir())?;
    let bytes = serde_json::to_vec_pretty(s).expect("settings serialize");
    fs::write(settings_path(), bytes)
}

/// Ensure the data directory exists.
pub fn ensure_data_dir() -> std::io::Result<()> {
    fs::create_dir_all(data_dir())
}

/// How many accounts can be pinned per platform.
pub const MAX_PINS: usize = 3;

/// Non-secret account metadata and one-time setup state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Meta {
    /// Display-name overrides keyed by `"<platform>:<id>"`.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Pinned account ids per platform, in pin order (at most [`MAX_PINS`]).
    #[serde(default)]
    pub pins: BTreeMap<String, Vec<String>>,
    /// Whether the first-run welcome has been completed.
    #[serde(default)]
    pub first_run_done: bool,
}

fn meta_path() -> PathBuf {
    data_dir().join("meta.json")
}

/// Load metadata, falling back to empty defaults.
pub fn load_meta() -> Meta {
    match fs::read(meta_path()) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => Meta::default(),
    }
}

/// Persist metadata to disk.
pub fn save_meta(m: &Meta) -> std::io::Result<()> {
    fs::create_dir_all(data_dir())?;
    let bytes = serde_json::to_vec_pretty(m).expect("meta serialize");
    fs::write(meta_path(), bytes)
}

/// Build the key used for label overrides.
pub fn label_key(platform: &str, id: &str) -> String {
    format!("{}:{}", platform, id)
}

/// Wipe every cached platform session snapshot (the account "blocks").
/// Keeps settings and meta; only removes `platforms/`.
pub fn wipe_platform_data() -> std::io::Result<()> {
    let dir = data_dir().join("platforms");
    if dir.is_dir() {
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

// ---------- remote control discovery file ----------

/// Discovery payload written to `remote.json` when the control API is running,
/// so trusted local tools (e.g. the Stream Deck plugin) can find and authenticate
/// to the loopback server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteInfo {
    pub enabled: bool,
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

pub fn remote_info_path() -> PathBuf {
    data_dir().join("remote.json")
}

/// Persist the discovery file.
pub fn write_remote_info(info: &RemoteInfo) -> std::io::Result<()> {
    fs::create_dir_all(data_dir())?;
    let bytes = serde_json::to_vec_pretty(info).expect("remote info serialize");
    fs::write(remote_info_path(), bytes)
}

/// Remove the discovery file (called when the control API is stopped).
pub fn clear_remote_info() {
    let _ = fs::remove_file(remote_info_path());
}
