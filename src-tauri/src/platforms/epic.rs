//! Epic Games account switching, built on the generic account-block engine.
//!
//! Targets the per-user launcher ("eglv2", late 2026). Its session is:
//!   - `auth\auth.json`: account info, plus the DPAPI-sealed refresh token when
//!     that is too big for Credential Manager
//!   - `auth\access-token-prod.dpapi`: cached access token and account id
//!   - Credential Manager entry [`CRED_TARGET`]: the refresh token otherwise
//! Switching = snapshot the current block, clear, restore the target's block.

use std::path::PathBuf;

use crate::account_block::{self, LoginItem, Spec};
use crate::i18n::t;
use crate::platforms::Account;
use crate::switcher::{self, EngineError};

const KEY: &str = "epic";
const KILL: &[&str] = &["EpicGamesLauncher.exe"];
const EXE: &str = r"%LocalAppData%\Epic Games\Launcher\EpicGamesLauncher.exe";
const AUTH_JSON: &str = r"%LocalAppData%\com.epicgames.eglv2\auth\auth.json";
const ACCESS_TOKEN: &str = r"%LocalAppData%\com.epicgames.eglv2\auth\access-token-prod.dpapi";
const CRED_TARGET: &str = "credentials.com.epicgames.eglv2.prod";

fn exe_path() -> Option<PathBuf> {
    Some(PathBuf::from(switcher::expand_env(EXE))).filter(|p| p.is_file())
}

fn spec(exe: &str) -> Spec {
    Spec {
        key: KEY,
        kill_names: KILL,
        exe: exe.to_string(),
        launch_args: vec![],
        login_items: vec![
            LoginItem::Path { live: AUTH_JSON.into(), cache_rel: "auth.json".into(), required: true },
            LoginItem::Path { live: ACCESS_TOKEN.into(), cache_rel: "access-token-prod.dpapi".into(), required: true },
            LoginItem::Cred {
                target: CRED_TARGET.into(),
                user: "credentials".into(),
                cache_rel: "refresh-token.dpapi".into(),
            },
        ],
        clear_live: vec![AUTH_JSON.into(), ACCESS_TOKEN.into()],
    }
}

/// Account id of the live session, or empty if not signed in / not installed.
fn current_uid() -> String {
    let read = || -> Option<String> {
        let sealed = std::fs::read(switcher::expand_env(ACCESS_TOKEN)).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&switcher::dpapi(&sealed, false).ok()?).ok()?;
        Some(v["account_id"].as_str()?.to_string())
    };
    read().unwrap_or_default()
}

/// Epic display name of the live session.
fn current_display_name() -> Option<String> {
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(switcher::expand_env(AUTH_JSON)).ok()?).ok()?;
    Some(v["prod"]["account_info"]["display_name"].as_str()?.to_string())
}

pub fn installed() -> bool {
    exe_path().is_some()
}

pub fn is_running() -> bool {
    switcher::is_running(KILL)
}

pub fn list_accounts() -> Result<Vec<Account>, EngineError> {
    let ids = account_block::read_ids(KEY);
    let cur = current_uid();
    let mut out: Vec<Account> = ids
        .iter()
        .map(|(uid, name)| Account {
            id: uid.clone(),
            name: name.clone(),
            account_name: String::new(),
            current: !cur.is_empty() && uid.eq_ignore_ascii_case(&cur),
            last_used: String::new(),
            platform: "epic",
        })
        .collect();
    out.sort_by(|a, b| b.name.to_lowercase().cmp(&a.name.to_lowercase()));
    Ok(out)
}

/// Snapshot the currently-signed-in Epic account under `name`.
pub fn save_current(name: &str) -> Result<Account, EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound(t("error.install", &[("platform", "Epic Games")])))?
        .to_string_lossy()
        .into_owned();
    let s = spec(&exe);
    let uid = account_block::save_current(&s, name, || {
        let u = current_uid();
        if u.is_empty() {
            return Err(EngineError::NotFound(t("error.epic_session", &[])));
        }
        Ok(u)
    })?;
    Ok(Account {
        id: uid,
        name: name.to_string(),
        account_name: String::new(),
        current: true,
        last_used: String::new(),
        platform: "epic",
    })
}

pub fn switch(uid: &str, relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound(t("error.install", &[("platform", "Epic Games")])))?
        .to_string_lossy()
        .into_owned();
    let s = spec(&exe);
    // Switching wipes the live session, so save an account we haven't seen yet.
    if let Some((cur, name)) = current_snapshot() {
        if cur != uid && !account_block::read_ids(KEY).contains_key(&cur) {
            account_block::save_current(&s, &name, || Ok(cur.clone()))?;
        }
    }
    account_block::switch(&s, uid, relaunch, || Ok(current_uid()))
}

pub fn remove(uid: &str) -> Result<(), EngineError> {
    let exe = exe_path()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    account_block::remove(&spec(&exe), uid)
}

/// Wipe the live Epic session and relaunch the launcher so the user can sign
/// into a new account themselves. The current session is snapshotted first so
/// signing out never loses it. Follow up with [`save_current`] to capture the
/// new login.
pub fn add_new(relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound(t("error.install", &[("platform", "Epic Games")])))?
        .to_string_lossy()
        .into_owned();
    account_block::add_new(&spec(&exe), relaunch, current_snapshot)
}

/// `(uid, name)` for the live session: its saved name, else its Epic display
/// name, else (unknown or already taken) its id.
fn current_snapshot() -> Option<(String, String)> {
    let uid = current_uid();
    if uid.is_empty() {
        return None;
    }
    let name = account_block::read_ids(KEY)
        .get(&uid)
        .cloned()
        .or_else(current_display_name)
        .filter(|n| !account_block::name_taken(KEY, &uid, n))
        .unwrap_or_else(|| uid.clone());
    Some((uid, name))
}

#[cfg(test)]
mod tests {
    /// Read-only check against the real launcher on this machine:
    /// `cargo test -- --ignored epic`
    #[test]
    #[ignore = "needs a signed-in Epic launcher"]
    fn reads_live_session() {
        assert!(super::installed());
        assert_eq!(super::current_uid().len(), 32);
        assert!(super::current_display_name().is_some());
        assert!(super::list_accounts().unwrap().iter().filter(|a| a.current).count() <= 1);
        // The refresh token must be somewhere we snapshot.
        let auth = std::fs::read_to_string(super::switcher::expand_env(super::AUTH_JSON)).unwrap();
        let cred = super::switcher::read_credential(super::CRED_TARGET).unwrap();
        assert!(cred.is_some() || auth.contains("refresh_token"));
    }
}
