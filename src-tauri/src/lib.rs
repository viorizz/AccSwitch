mod account_block;
mod leveldb_reader;
mod platforms;
mod state;
mod switcher;
mod telemetry;
mod vdf;

use platforms::steam::SteamAccount;
use state::{Meta, Settings};
use tauri::Manager;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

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

// ---------- Discord ----------

#[tauri::command]
fn discord_installed() -> bool {
    platforms::discord::installed()
}

#[tauri::command]
fn discord_running() -> bool {
    platforms::discord::is_running()
}

#[tauri::command]
fn discord_list_accounts() -> Result<Vec<platforms::Account>, String> {
    platforms::discord::list_accounts().map_err(err_str)
}

#[tauri::command]
fn discord_save_current(name: String) -> Result<platforms::Account, String> {
    platforms::discord::save_current(&name).map_err(err_str)
}

#[tauri::command]
fn discord_switch(uid: String, relaunch: bool) -> Result<(), String> {
    platforms::discord::switch(&uid, relaunch).map_err(err_str)
}

#[tauri::command]
fn discord_remove(uid: String) -> Result<(), String> {
    platforms::discord::remove(&uid).map_err(err_str)
}

#[tauri::command]
fn discord_add_new(relaunch: bool) -> Result<(), String> {
    platforms::discord::add_new(relaunch).map_err(err_str)
}

// ---------- Settings ----------

#[tauri::command]
fn get_settings() -> Settings {
    state::load_settings()
}

#[tauri::command]
fn save_settings_cmd(settings: Settings) -> Result<(), String> {
    state::save_settings(&settings).map_err(err_str)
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
        .setup(|app| {
            // System tray: Show / Quit.
            let show_i = MenuItem::with_id(app, "show", "Show AccSwitch", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;
            let _tray = TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("AccSwitch")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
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

            // Global hotkey: Ctrl+Space shows/hides the panel.
            let shortcut = Shortcut::new(Some(Modifiers::CONTROL), Code::Space);
            app.global_shortcut()
                .on_shortcut(shortcut, |app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        toggle_main(app);
                    }
                })?;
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
            get_meta,
            set_label,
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
