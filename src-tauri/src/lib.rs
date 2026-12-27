mod account_block;
mod i18n;
#[cfg(feature = "discord")]
mod leveldb_reader;
mod platforms;
mod remote;
mod state;
mod switcher;
mod telemetry;
mod vdf;

use std::sync::Mutex;

use platforms::steam::SteamAccount;
use state::{Keybinds, Meta, Settings};
use tauri::Manager;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// Holds runtime-only data the app needs to mutate after setup. Currently the
/// currently-registered global shortcut, so it can be cleanly swapped on rebind.
#[derive(Default)]
struct AppState {
    global_shortcut: Mutex<Option<Shortcut>>,
    /// Running loopback control server, if `remote_control.enabled`.
    remote: Mutex<Option<RemoteRuntime>>,
    /// Tray menu items (show, quit), kept to retitle them on language change.
    tray_items: Mutex<Option<(MenuItem<tauri::Wry>, MenuItem<tauri::Wry>)>>,
}

/// A live control server plus the port it bound to (for status display).
struct RemoteRuntime {
    server: remote::ServerHandle,
    port: u16,
}

fn err_str<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---------- updates / release info ----------

const RELEASE_URL: &str = "https://github.com/viorizz/AccSwitch/releases/latest/download/latest.json";

#[derive(serde::Serialize)]
struct ReleaseInfo {
    latest_version: String,
    notes: String,
    pub_date: String,
    current_version: String,
    update_available: bool,
    fetched: bool,
}

fn empty_info(cur: &str) -> ReleaseInfo {
    ReleaseInfo {
        latest_version: String::new(),
        notes: String::new(),
        pub_date: String::new(),
        current_version: cur.to_string(),
        update_available: false,
        fetched: false,
    }
}

fn newer(a: &str, b: &str) -> bool {
    let pa: Vec<u64> = a.split('.').filter_map(|s| s.trim().parse().ok()).collect();
    let pb: Vec<u64> = b.split('.').filter_map(|s| s.trim().parse().ok()).collect();
    pa > pb
}

/// Fetch the latest GitHub release manifest (`latest.json`) so the UI can show
/// the newest version + patch notes. Runs server-side, so no web network scope.
#[tauri::command]
fn get_release_info(app: tauri::AppHandle) -> Result<ReleaseInfo, String> {
    let cur = app.package_info().version.to_string();
    let client = match reqwest::blocking::Client::builder()
        .user_agent("AccSwitch-Updater")
        .timeout(std::time::Duration::from_secs(15))
        .build()
    {
        Ok(c) => c,
        Err(_) => return Ok(empty_info(&cur)),
    };
    let v: serde_json::Value = match client
        .get(RELEASE_URL)
        .send()
        .and_then(|r| r.json::<serde_json::Value>())
    {
        Ok(v) => v,
        Err(_) => return Ok(empty_info(&cur)),
    };
    let latest = v["version"].as_str().unwrap_or("").to_string();
    Ok(ReleaseInfo {
        latest_version: latest.clone(),
        notes: v["notes"].as_str().unwrap_or("").to_string(),
        pub_date: v["pub_date"].as_str().unwrap_or("").to_string(),
        current_version: cur.clone(),
        update_available: newer(&latest, &cur),
        fetched: true,
    })
}

// ---------- launch on boot ----------

#[tauri::command]
fn autostart_enable(app: tauri::AppHandle) -> Result<(), String> {
    app.autolaunch().enable().map_err(err_str)
}

#[tauri::command]
fn autostart_disable(app: tauri::AppHandle) -> Result<(), String> {
    app.autolaunch().disable().map_err(err_str)
}

#[tauri::command]
fn autostart_is_enabled(app: tauri::AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

// ---------- Steam ----------

#[tauri::command]
fn steam_installed() -> bool {
    platforms::steam::installed()
}

#[tauri::command]
fn steam_running() -> bool {
    platforms::steam::is_running()
}

#[tauri::command]
fn steam_list_accounts() -> Result<Vec<SteamAccount>, String> {
    platforms::steam::list_accounts().map_err(err_str)
}

#[tauri::command]
fn steam_switch(steam_id64: String, relaunch: bool) -> Result<(), String> {
    platforms::steam::switch(&steam_id64, relaunch).map_err(err_str)
}

#[tauri::command]
fn steam_remove(steam_id64: String) -> Result<(), String> {
    platforms::steam::remove(&steam_id64).map_err(err_str)
}

#[tauri::command]
fn steam_sign_out(relaunch: bool) -> Result<(), String> {
    platforms::steam::sign_out_current(relaunch).map_err(err_str)
}

// ---------- Epic ----------

#[tauri::command]
fn epic_installed() -> bool {
    platforms::epic::installed()
}

#[tauri::command]
fn epic_running() -> bool {
    platforms::epic::is_running()
}

#[tauri::command]
fn epic_list_accounts() -> Result<Vec<platforms::Account>, String> {
    platforms::epic::list_accounts().map_err(err_str)
}

#[tauri::command]
fn epic_save_current(name: String) -> Result<platforms::Account, String> {
    platforms::epic::save_current(&name).map_err(err_str)
}

#[tauri::command]
fn epic_switch(uid: String, relaunch: bool) -> Result<(), String> {
    platforms::epic::switch(&uid, relaunch).map_err(err_str)
}

#[tauri::command]
fn epic_remove(uid: String) -> Result<(), String> {
    platforms::epic::remove(&uid).map_err(err_str)
}

#[tauri::command]
fn epic_add_new(relaunch: bool) -> Result<(), String> {
    platforms::epic::add_new(relaunch).map_err(err_str)
}

// ---------- Discord (feature-gated; ships disabled, see README) ----------
//
// The real implementation only builds with `--features discord`. Without it,
// the commands stay registered but report "not installed" / "disabled" so the
// IPC surface never changes shape between builds.

#[cfg_attr(feature = "discord", allow(dead_code))]
const DISCORD_DISABLED: &str =
    "Discord support is disabled in this build of AccSwitch.";

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_installed() -> bool {
    platforms::discord::installed()
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_installed() -> bool {
    false
}

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_running() -> bool {
    platforms::discord::is_running()
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_running() -> bool {
    false
}

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_list_accounts() -> Result<Vec<platforms::Account>, String> {
    platforms::discord::list_accounts().map_err(err_str)
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_list_accounts() -> Result<Vec<platforms::Account>, String> {
    Ok(Vec::new())
}

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_save_current(name: String) -> Result<platforms::Account, String> {
    platforms::discord::save_current(&name).map_err(err_str)
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_save_current(_name: String) -> Result<platforms::Account, String> {
    Err(DISCORD_DISABLED.into())
}

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_switch(uid: String, relaunch: bool) -> Result<(), String> {
    platforms::discord::switch(&uid, relaunch).map_err(err_str)
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_switch(_uid: String, _relaunch: bool) -> Result<(), String> {
    Err(DISCORD_DISABLED.into())
}

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_remove(uid: String) -> Result<(), String> {
    platforms::discord::remove(&uid).map_err(err_str)
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_remove(_uid: String) -> Result<(), String> {
    Ok(())
}

#[cfg(feature = "discord")]
#[tauri::command]
fn discord_add_new(relaunch: bool) -> Result<(), String> {
    platforms::discord::add_new(relaunch).map_err(err_str)
}

#[cfg(not(feature = "discord"))]
#[tauri::command]
fn discord_add_new(_relaunch: bool) -> Result<(), String> {
    Err(DISCORD_DISABLED.into())
}

// ---------- Settings ----------

#[tauri::command]
fn get_settings() -> Settings {
    state::load_settings()
}

#[tauri::command]
fn save_settings_cmd(app: tauri::AppHandle, settings: Settings) -> Result<(), String> {
    state::save_settings(&settings).map_err(err_str)?;
    if let Ok(guard) = app.state::<AppState>().tray_items.lock() {
        if let Some((show, quit)) = guard.as_ref() {
            let _ = show.set_text(i18n::t("tray.show", &[]));
            let _ = quit.set_text(i18n::t("tray.quit", &[]));
        }
    }
    Ok(())
}

// ---------- Keybinds ----------

/// Update a single key binding. `key` is one of `show_hide`, `hide_window`,
/// `quick_switch`. The global hotkey is re-registered before persisting; on
/// failure the setting is left untouched and the error is returned.
#[tauri::command]
fn set_keybind(app: tauri::AppHandle, key: String, value: String) -> Result<Keybinds, String> {
    let mut s = state::load_settings();
    let v = value.trim().to_string();
    match key.as_str() {
        "show_hide" => {
            // Register first; if the OS rejects it, don't persist the change.
            register_global(&app, &v)?;
            s.keybinds.show_hide = v;
        }
        "hide_window" => {
            if v.is_empty() {
                return Err(i18n::t("error.hide_key_empty", &[]));
            }
            s.keybinds.hide_window = v;
        }
        "quick_switch" => {
            let d = v.chars().next().unwrap_or('0');
            if !d.is_ascii_digit() || d == '0' {
                return Err(i18n::t("error.quick_digit", &[]));
            }
            s.keybinds.quick_switch = d.to_string();
        }
        other => return Err(format!("Unknown keybind \"{}\"", other)),
    }
    state::save_settings(&s).map_err(err_str)?;
    Ok(s.keybinds.clone())
}

/// Restore every key binding to its default and re-register the global hotkey.
#[tauri::command]
fn reset_keybinds(app: tauri::AppHandle) -> Result<Keybinds, String> {
    let defaults = Keybinds::default();
    register_global(&app, &defaults.show_hide)?;
    let mut s = state::load_settings();
    s.keybinds = defaults.clone();
    state::save_settings(&s).map_err(err_str)?;
    Ok(defaults)
}

// ---------- Remote control (Stream Deck / external tools) ----------

#[derive(serde::Serialize)]
struct RemoteStatus {
    enabled: bool,
    running: bool,
    port: u16,
}

fn remote_status(app: &tauri::AppHandle) -> RemoteStatus {
    let s = state::load_settings().remote_control;
    let running_port = app
        .state::<AppState>()
        .remote
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|r| r.port));
    RemoteStatus {
        enabled: s.enabled,
        running: running_port.is_some(),
        port: running_port.unwrap_or(s.port),
    }
}

/// Start or stop the loopback control server so its running state matches the
/// persisted setting. Idempotent.
fn apply_remote_control(app: &tauri::AppHandle) -> Result<(), String> {
    let enabled = state::load_settings().remote_control.enabled;

    // Decide under the lock, act outside it (start()/shutdown() are blocking).
    let action = app
        .state::<AppState>()
        .remote
        .lock()
        .map(|mut g| {
            let running = g.is_some();
            match (enabled, running) {
                (true, false) => StartStop::Start,
                (false, true) => StartStop::Stop(g.take()),
                _ => StartStop::None,
            }
        })
        .unwrap_or(StartStop::None);

    match action {
        StartStop::None => Ok(()),
        StartStop::Start => {
            let port = state::load_settings().remote_control.port;
            match remote::start(app.clone(), port) {
                Ok((server, info)) => {
                    if let Err(e) = state::write_remote_info(&info) {
                        // Server is up but we can't advertise it — undo.
                        server.shutdown();
                        return Err(err_str(e));
                    }
                    if let Ok(mut g) = app.state::<AppState>().remote.lock() {
                        *g = Some(RemoteRuntime { server, port: info.port });
                    }
                    Ok(())
                }
                Err(e) => {
                    state::clear_remote_info();
                    Err(e)
                }
            }
        }
        StartStop::Stop(handle) => {
            if let Some(rt) = handle {
                rt.server.shutdown();
            }
            state::clear_remote_info();
            Ok(())
        }
    }
}

enum StartStop {
    None,
    Start,
    Stop(Option<RemoteRuntime>),
}

#[tauri::command]
fn get_remote_status(app: tauri::AppHandle) -> RemoteStatus {
    remote_status(&app)
}

#[tauri::command]
fn set_remote_control(app: tauri::AppHandle, enabled: bool, port: u16) -> Result<RemoteStatus, String> {
    {
        let mut s = state::load_settings();
        s.remote_control.enabled = enabled;
        s.remote_control.port = port;
        state::save_settings(&s).map_err(err_str)?;
    }
    apply_remote_control(&app)?;
    Ok(remote_status(&app))
}

// ---------- Account metadata (labels) + first run ----------

#[tauri::command]
fn get_meta() -> Meta {
    state::load_meta()
}

#[tauri::command]
fn set_label(platform: String, id: String, label: String) -> Result<Meta, String> {
    let mut m = state::load_meta();
    let key = state::label_key(&platform, &id);
    let l = label.trim();
    if l.is_empty() {
        m.labels.remove(&key);
    } else {
        m.labels.insert(key, l.to_string());
    }
    state::save_meta(&m).map_err(err_str)?;
    Ok(m)
}

/// Replace the pinned accounts of one platform.
#[tauri::command]
fn set_pins(platform: String, ids: Vec<String>) -> Result<Meta, String> {
    if ids.len() > state::MAX_PINS {
        return Err(i18n::t("error.pin_limit", &[("max", &state::MAX_PINS.to_string())]));
    }
    let mut m = state::load_meta();
    m.pins.insert(platform, ids);
    state::save_meta(&m).map_err(err_str)?;
    Ok(m)
}

#[tauri::command]
fn complete_first_run() -> Result<(), String> {
    let mut m = state::load_meta();
    m.first_run_done = true;
    state::save_meta(&m).map_err(err_str)
}

#[tauri::command]
fn open_data_dir() -> Result<(), String> {
    let dir = state::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    std::process::Command::new("explorer.exe")
        .arg(dir.as_os_str())
        .spawn()
        .map_err(err_str)?;
    Ok(())
}

#[tauri::command]
fn wipe_all_sessions() -> Result<(), String> {
    state::wipe_platform_data().map_err(err_str)
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Ctrl+Space / tray-click behaviour: hide when focused, otherwise surface.
fn toggle_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let visible = w.is_visible().unwrap_or(false);
        let focused = w.is_focused().unwrap_or(false);
        if visible && focused {
            let _ = w.hide();
        } else {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
}

// ---------- configurable global hotkey ----------

/// Translate a normalized keybind string (e.g. `"Ctrl+Space"`, `"Win+Z"`)
/// into the form Tauri's `Shortcut` parser expects (`"Control+Space"`,
/// `"Super+KeyZ"`). Digits become `DigitN`, single letters become `KeyX`.
fn tauri_combo(normalized: &str) -> String {
    let mut parts: Vec<String> = normalized
        .split('+')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    // Map the final (key) token to a Tauri `Code` name.
    let mapped_key: Option<String> = parts.last().map(|last| {
        let l = last.to_lowercase();
        match l.as_str() {
            "esc" | "escape" => "Escape".to_string(),
            "space" => "Space".to_string(),
            "enter" | "return" => "Enter".to_string(),
            "tab" => "Tab".to_string(),
            "backspace" => "Backspace".to_string(),
            "insert" => "Insert".to_string(),
            "del" | "delete" => "Delete".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            "pageup" => "PageUp".to_string(),
            "pagedown" => "PageDown".to_string(),
            "up" => "ArrowUp".to_string(),
            "down" => "ArrowDown".to_string(),
            "left" => "ArrowLeft".to_string(),
            "right" => "ArrowRight".to_string(),
            s if s.len() == 1 && s.chars().next().unwrap().is_ascii_digit() => {
                format!("Digit{}", last)
            }
            s if s.len() == 1 && s.chars().next().unwrap().is_ascii_alphabetic() => {
                let up = last.chars().next().unwrap().to_ascii_uppercase();
                format!("Key{}", up)
            }
            _ => last.clone(),
        }
    });
    if let (Some(last), Some(mk)) = (parts.last_mut(), mapped_key) {
        *last = mk;
    }

    // Normalize modifier spellings across all tokens.
    for p in parts.iter_mut() {
        *p = match p.to_lowercase().as_str() {
            "ctrl" => "Control".to_string(),
            "opt" | "option" => "Alt".to_string(),
            "win" | "meta" | "cmd" | "command" => "Super".to_string(),
            other => other.to_string(),
        };
    }
    parts.join("+")
}

/// Unregister any previously-bound global shortcut, then register `combo`
/// (parsed from the normalized form). An empty `combo` disables the hotkey.
fn register_global(app: &tauri::AppHandle, combo: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.global_shortcut.lock() {
        if let Some(old) = guard.take() {
            let _ = app.global_shortcut().unregister(old);
        }
    }
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return Ok(()); // hotkey intentionally disabled
    }
    let tcombo = tauri_combo(trimmed);
    let shortcut: Shortcut = tcombo
        .parse::<Shortcut>()
        .map_err(|e| i18n::t("error.shortcut", &[("combo", trimmed), ("error", &e.to_string())]))?;
    app.global_shortcut()
        .on_shortcut(shortcut.clone(), |app, _s, event| {
            if event.state == ShortcutState::Pressed {
                toggle_main(app);
            }
        })
        .map_err(err_str)?;
    if let Ok(mut guard) = state.global_shortcut.lock() {
        *guard = Some(shortcut);
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = state::ensure_data_dir();
    // Telemetry seam: disabled by default; no-op until a backend is wired in.
    let _telemetry = telemetry::Disabled;

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(AppState::default())
        .setup(|app| {
            // System tray: Show / Quit.
            let show_i = MenuItem::with_id(app, "show", i18n::t("tray.show", &[]), true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", i18n::t("tray.quit", &[]), true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;
            if let Ok(mut g) = app.state::<AppState>().tray_items.lock() {
                *g = Some((show_i, quit_i));
            }
            let _tray = TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("AccSwitch")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => {
                        state::clear_remote_info();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main(tray.app_handle());
                    }
                })
                .build(app)?;

            // Global hotkey: surface / hide the panel. Driven by user settings
            // (defaults to Ctrl+Space); rebinding happens via `set_keybind`.
            let show_hide = state::load_settings().keybinds.show_hide.clone();
            register_global(app.handle(), &show_hide)?;

            // Optional loopback control API for the Stream Deck plugin, etc.
            apply_remote_control(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Close button hides to tray instead of quitting.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            steam_installed,
            steam_running,
            steam_list_accounts,
            steam_switch,
            steam_remove,
            steam_sign_out,
            epic_installed,
            epic_running,
            epic_list_accounts,
            epic_save_current,
            epic_switch,
            epic_remove,
            epic_add_new,
            discord_installed,
            discord_running,
            discord_list_accounts,
            discord_save_current,
            discord_switch,
            discord_remove,
            discord_add_new,
            get_settings,
            save_settings_cmd,
            set_keybind,
            reset_keybinds,
            get_remote_status,
            set_remote_control,
            get_meta,
            set_label,
            set_pins,
            complete_first_run,
            open_data_dir,
            wipe_all_sessions,
            get_release_info,
            autostart_enable,
            autostart_disable,
            autostart_is_enabled,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
