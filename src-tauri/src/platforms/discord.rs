//! Discord account switching, built on the generic account-block engine.
//!
//! Session state (from Platforms.json): a set of files and directories under
//! `%AppData%\discord\` — most importantly `Local Storage\leveldb\`, which holds
//! the login. The unique id and display name are read from that leveldb's
//! `_https://discord.comMultiAccountStore` key (see [`leveldb_reader`]).
//!
//! Switching = close Discord (Electron), swap the whole session file set for
//! the target account's snapshot, relaunch. No tokens are interpreted; the
//! leveldb bytes are copied verbatim.

use std::path::PathBuf;

use crate::account_block::{self, LoginItem, Spec};
use crate::leveldb_reader;
use crate::platforms::Account;
use crate::switcher::{self, EngineError};

const KEY: &str = "discord";
const KILL: &[&str] = &["Discord.exe"];

fn exe_path() -> Option<PathBuf> {
    let p = switcher::expand_env(r"%LocalAppData%\Discord\Update.exe");
    if PathBuf::from(&p).is_file() {
        Some(PathBuf::from(p))
    } else {
        None
    }
}

fn spec(exe: &str) -> Spec {
    let base = r"%AppData%\discord";
    Spec {
        key: KEY,
        kill_names: KILL,
        exe: exe.to_string(),
        launch_args: vec!["--processStart".into(), "Discord.exe".into()],
        login_items: vec![
            LoginItem::Path { live: format!(r"{}\blob_storage", base), cache_rel: "blob_storage".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Cache\index", base), cache_rel: r"Cache\index".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Cache\data_*", base), cache_rel: r"Cache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Code Cache\js\index-dir\the-real-index", base), cache_rel: r"Code Cache\js\index-dir\the-real-index".into(), required: false },
            LoginItem::Path { live: format!(r"{}\DawnGraphiteCache\data_*", base), cache_rel: r"DawnGraphiteCache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\DawnWebGPUCache\data_*", base), cache_rel: r"DawnWebGPUCache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\GPUCache\data_*", base), cache_rel: r"GPUCache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Local Storage\leveldb", base), cache_rel: r"Local Storage\leveldb".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Network", base), cache_rel: "Network".into(), required: false },
            LoginItem::Path { live: format!(r"{}\sentry", base), cache_rel: "sentry".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Service Worker\CacheStorage", base), cache_rel: r"Service Worker\CacheStorage".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Session Storage", base), cache_rel: r"Session Storage".into(), required: false },
            LoginItem::Path { live: format!(r"{}\shared_proto_db", base), cache_rel: "shared_proto_db".into(), required: false },
            LoginItem::Path { live: format!(r"{}\settings.json", base), cache_rel: "settings.json".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Network Persistent State", base), cache_rel: "Network Persistent State".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Preferences", base), cache_rel: "Preferences".into(), required: false },
            LoginItem::Path { live: format!(r"{}\TransportSecurity", base), cache_rel: "TransportSecurity".into(), required: false },
        ],
        // PathListToClear == SAME_AS_LOGIN_FILES: wipe the live session first.
        clear_live: vec![
            format!(r"{}\blob_storage", base),
            format!(r"{}\Cache\index", base),
            format!(r"{}\Cache\data_*", base),
            format!(r"{}\Code Cache\js\index-dir\the-real-index", base),
            format!(r"{}\DawnGraphiteCache\data_*", base),
            format!(r"{}\DawnWebGPUCache\data_*", base),
            format!(r"{}\GPUCache\data_*", base),
            format!(r"{}\Local Storage\leveldb", base),
            format!(r"{}\Network", base),
            format!(r"{}\sentry", base),
            format!(r"{}\Service Worker\CacheStorage", base),
            format!(r"{}\Session Storage", base),
            format!(r"{}\shared_proto_db", base),
            format!(r"{}\settings.json", base),
            format!(r"{}\Network Persistent State", base),
            format!(r"{}\Preferences", base),
            format!(r"{}\TransportSecurity", base),
        ],
    }
}

fn current_uid() -> String {
    leveldb_reader::read_identity()
        .map(|i| i.id)
        .unwrap_or_default()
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
            platform: "discord",
        })
        .collect();
    out.sort_by(|a, b| b.name.to_lowercase().cmp(&a.name.to_lowercase()));
    Ok(out)
}

/// Snapshot the currently-signed-in Discord account. If `name` is empty, the
/// live username from the leveldb is used.
pub fn save_current(name: &str) -> Result<Account, EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    let identity = leveldb_reader::read_identity()
        .ok_or_else(|| EngineError::NotFound("Discord session (sign in first)".into()))?;
    let display = {
        let n = name.trim();
        if n.is_empty() {
            identity.username.clone()
        } else {
            n.to_string()
        }
    };
    if display.is_empty() {
        return Err(EngineError::Other("could not determine an account name".into()));
    }
    let id = identity.id.clone();
    let s = spec(&exe);
    account_block::save_current(&s, &display, || Ok(id.clone()))?;
    Ok(Account {
        id,
        name: display,
        account_name: identity.username,
        current: true,
        last_used: String::new(),
        platform: "discord",
    })
}

pub fn switch(uid: &str, relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    let s = spec(&exe);
    account_block::switch(&s, uid, relaunch, || Ok(current_uid()))
}

pub fn remove(uid: &str) -> Result<(), EngineError> {
    let exe = exe_path()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    account_block::remove(&spec(&exe), uid)
}

/// Wipe Discord's live session and relaunch so the user can sign into a new
/// account. The current session is snapshotted first (under its saved name, or
/// the live username) so signing out never loses an account. Follow up with
/// [`save_current`] to capture the new login.
///
/// Caveat: if the default browser still holds a live discord.com session,
/// Discord's passwordless "log in with browser" flow re-signs the same account
/// in within seconds of the relaunch (it opens the browser itself). We detect
/// that resurrection and surface actionable guidance instead of silently
/// pretending the sign-out stuck.
pub fn add_new(relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    let prior_uid = current_snapshot().map(|(uid, _)| uid);
    account_block::add_new(&spec(&exe), relaunch, current_snapshot)?;

    if relaunch {
        if let Some(old_uid) = prior_uid {
            if same_account_resurrected(&old_uid) {
                return Err(EngineError::Other(RESURRECTION_MSG.into()));
            }
        }
    }
    Ok(())
}

/// After a wipe + relaunch, poll the fresh profile for a while. True if the
/// SAME account reappears — Discord's browser handoff re-logged it in. A
/// different uid is fine (the user is already signing into the new account),
/// and nothing within the window means the login screen is up as intended.
fn same_account_resurrected(old_uid: &str) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if let Some(identity) = leveldb_reader::read_identity() {
            return identity.id == old_uid;
        }
    }
    false
}

/// Guidance shown when Discord's browser handoff defeats the sign-out.
const RESURRECTION_MSG: &str = "Discord signed back in automatically: your web browser is still logged into discord.com and approved the login. To add a different account, first log out of discord.com in your browser (avatar → Log Out), then run Add account again.";

/// `(uid, display_name)` for the live session, if Discord is signed in.
/// Prefers the name already saved in `ids.json` so renames stick.
fn current_snapshot() -> Option<(String, String)> {
    let identity = leveldb_reader::read_identity()?;
    let ids = account_block::read_ids(KEY);
    let name = match ids.get(&identity.id) {
        Some(n) if !n.trim().is_empty() => n.clone(),
        _ if !identity.username.is_empty() => identity.username.clone(),
        _ => return None,
    };
    Some((identity.id, name))
}
