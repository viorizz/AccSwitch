//! Generic account-block engine for the "freeze / swap / unfreeze" platforms
//! (Epic, Discord). Each platform owns a [`Spec`] describing its session files
//! and Credential Manager entries; this module snapshots that block into a per-account
//! cache and restores it to switch accounts.
//!
//! Storage layout under `%AppData%\AccSwitch\platforms\<key>\`:
//!   - `ids.json`  → `{ "<uniqueId>": "<displayName>" }`
//!   - `<safeName>/`  → copied login files (credentials DPAPI-encrypted)
//!
//! No credentials are interpreted: files and credential blobs are copied verbatim
//! and only ever written back to the same platform's own locations.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::state;
use crate::switcher::{self, expand_env, has_glob, EngineError};

/// One piece of session state to snapshot and restore.
#[allow(dead_code)]
pub enum LoginItem {
    /// A file, directory, or glob of files copied to/from `cache_rel`.
    Path { live: String, cache_rel: String, required: bool },
    /// A generic Windows Credential Manager entry, stored DPAPI-encrypted at
    /// `cache_rel`. Always optional: its absence is itself part of the session.
    Cred { target: String, user: String, cache_rel: String },
}

/// A platform's switcher definition.
pub struct Spec {
    pub key: &'static str,
    pub kill_names: &'static [&'static str],
    pub exe: String,
    pub launch_args: Vec<String>,
    pub login_items: Vec<LoginItem>,
    /// Live paths/globs to wipe before restoring (Discord's "SAME_AS_LOGIN_FILES").
    pub clear_live: Vec<String>,
}

// ---------- storage paths ----------

pub fn platform_dir(key: &str) -> PathBuf {
    state::data_dir().join("platforms").join(key)
}

fn ids_path(key: &str) -> PathBuf {
    platform_dir(key).join("ids.json")
}

pub fn cache_root(key: &str, name: &str) -> PathBuf {
    platform_dir(key).join(sanitize_name(name))
}

/// Read the uid → display-name map.
pub fn read_ids(key: &str) -> BTreeMap<String, String> {
    match fs::read(ids_path(key)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => BTreeMap::new(),
    }
}

pub fn write_ids(key: &str, map: &BTreeMap<String, String>) -> Result<(), EngineError> {
    fs::create_dir_all(platform_dir(key))?;
    let bytes = serde_json::to_vec_pretty(map).expect("ids serialize");
    fs::write(ids_path(key), bytes).map_err(EngineError::Io)
}

fn sanitize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.trim().chars() {
        match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => out.push('_'),
            c if (c as u32) < 0x20 => out.push('_'),
            _ => out.push(c),
        }
    }
    // Windows drops trailing dots/spaces itself; doing it here keeps names
    // comparable and stops ".." from escaping the platform dir.
    let out = out.trim_end_matches(['.', ' ']);
    if out.is_empty() { "_".into() } else { out.to_string() }
}

/// True if `name` maps to the snapshot folder of a different account.
pub fn name_taken(key: &str, uid: &str, name: &str) -> bool {
    let dir = sanitize_name(name).to_lowercase();
    read_ids(key).iter().any(|(u, n)| u != uid && sanitize_name(n).to_lowercase() == dir)
}

// ---------- file helpers ----------

fn rm_rf(p: &Path) {
    let meta = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(_) => return,
    };
    let _ = if meta.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) };
}

fn copy_file(src: &Path, dst: &Path) -> Result<(), EngineError> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(src, dst).map_err(EngineError::Io)?;
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<(), EngineError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            copy_file(&from, &to)?;
        }
    }
    Ok(())
}

/// Resolve where a non-glob source lands inside the cache root. A trailing
/// separator (or empty) on `cache_rel` means "into a directory".
fn cache_target(cache_root: &Path, cache_rel: &str, src_basename: &str) -> PathBuf {
    let ends_dir = cache_rel.is_empty() || cache_rel.ends_with('/') || cache_rel.ends_with('\\');
    if ends_dir {
        cache_root.join(cache_rel.trim_end_matches(['/', '\\'])).join(src_basename)
    } else {
        cache_root.join(cache_rel)
    }
}

// ---------- snapshot (save) ----------

/// Snapshot the currently-live session for `account_name`, returning its uid.
/// `resolve_uid` reads the platform's current unique id from live state.
pub fn save_current<F>(spec: &Spec, account_name: &str, resolve_uid: F) -> Result<String, EngineError>
where
    F: Fn() -> Result<String, EngineError>,
{
    switcher::kill_by_names(spec.kill_names)?;
    switcher::wait_until_none(spec.kill_names, Duration::from_secs(15));

    let uid = resolve_uid()?;
    if name_taken(spec.key, &uid, account_name) {
        return Err(EngineError::Other(format!("\"{}\" is already used by another account", account_name)));
    }
    let dest = cache_root(spec.key, account_name);
    rm_rf(&dest);
    fs::create_dir_all(&dest)?;

    for item in &spec.login_items {
        match item {
            LoginItem::Path { live, cache_rel, required } => {
                let live_expanded = expand_env(live);
                if has_glob(&live_expanded) {
                    let target_dir = dest.join(cache_rel.trim_end_matches(['/', '\\']));
                    fs::create_dir_all(&target_dir)?;
                    let matched: Vec<PathBuf> = glob::glob(&live_expanded)
                        .map_err(|e| EngineError::Other(e.to_string()))?
                        .flatten()
                        .collect();
                    if matched.is_empty() && *required {
                        return Err(EngineError::NotFound(live_expanded));
                    }
                    for m in matched {
                        let base = m.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let to = target_dir.join(&base);
                        if m.is_dir() { copy_dir(&m, &to)?; } else { copy_file(&m, &to)?; }
                    }
                    continue;
                }
                let meta = match fs::symlink_metadata(&live_expanded) {
                    Ok(m) => m,
                    Err(e) => {
                        if *required {
                            return Err(EngineError::Io(e));
                        }
                        continue;
                    }
                };
                if meta.is_dir() {
                    let target_dir = dest.join(cache_rel.trim_end_matches(['/', '\\']));
                    copy_dir(Path::new(&live_expanded), &target_dir)?;
                } else {
                    let base = Path::new(&live_expanded)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let to = cache_target(&dest, cache_rel, &base);
                    if let Err(e) = copy_file(Path::new(&live_expanded), &to) {
                        if *required {
                            return Err(e);
                        }
                    }
                }
            }
            LoginItem::Cred { target, cache_rel, .. } => {
                if let Some(blob) = switcher::read_credential(target)? {
                    fs::write(dest.join(cache_rel), switcher::dpapi(&blob, true)?)?;
                }
            }
        }
    }

    let mut ids = read_ids(spec.key);
    ids.insert(uid.clone(), account_name.to_string());
    write_ids(spec.key, &ids)?;

    Ok(uid)
}

// ---------- restore (login) ----------

/// Fail unless every required file is in the snapshot. Called before anything
/// live is touched, so an unusable snapshot can't sign the user out.
fn check_snapshot(spec: &Spec, account_name: &str) -> Result<(), EngineError> {
    let src = cache_root(spec.key, account_name);
    let ok = src.is_dir()
        && spec.login_items.iter().all(|i| match i {
            LoginItem::Path { cache_rel, required: true, .. } => {
                src.join(cache_rel.trim_end_matches(['/', '\\'])).exists()
            }
            _ => true,
        });
    if ok {
        return Ok(());
    }
    Err(EngineError::Other(format!(
        "the saved session for \"{}\" is missing or outdated. Sign into it once and save it again",
        account_name
    )))
}

fn restore(spec: &Spec, account_name: &str) -> Result<(), EngineError> {
    let src = cache_root(spec.key, account_name);
    if !src.is_dir() {
        return Err(EngineError::NotFound(format!("account cache: {}", src.display())));
    }

    for item in &spec.login_items {
        match item {
            LoginItem::Path { live, cache_rel, required } => {
                let live_expanded = expand_env(live);
                if has_glob(&live_expanded) {
                    let cache_dir = src.join(cache_rel.trim_end_matches(['/', '\\']));
                    let dest_base = switcher::split_glob(&live_expanded).0;
                    match fs::read_dir(&cache_dir) {
                        Ok(entries) => {
                            for e in entries.flatten() {
                                let from = e.path();
                                let to = dest_base.join(e.file_name());
                                if from.is_dir() { copy_dir(&from, &to)?; } else { copy_file(&from, &to)?; }
                            }
                        }
                        Err(e) if *required => return Err(EngineError::Io(e)),
                        Err(_) => {}
                    }
                } else {
                    let cache_path = src.join(cache_rel.trim_end_matches(['/', '\\']));
                    match fs::symlink_metadata(&cache_path) {
                        Ok(m) if m.is_dir() => {
                            copy_dir(&cache_path, Path::new(&live_expanded))?;
                        }
                        Ok(_) => {
                            if let Some(parent) = Path::new(&live_expanded).parent() {
                                fs::create_dir_all(parent)?;
                            }
                            if let Err(e) = copy_file(&cache_path, Path::new(&live_expanded)) {
                                if *required {
                                    return Err(e);
                                }
                            }
                        }
                        Err(e) if *required => return Err(EngineError::Io(e)),
                        Err(_) => {}
                    }
                }
            }
            LoginItem::Cred { target, user, cache_rel } => match fs::read(src.join(cache_rel)) {
                Ok(b) => switcher::write_credential(target, user, &switcher::dpapi(&b, false)?)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => switcher::delete_credential(target)?,
                Err(e) => return Err(EngineError::Io(e)),
            },
        }
    }
    Ok(())
}

// ---------- clear ----------

/// Delete the live session: `spec.clear_live` paths plus any credentials.
pub fn clear_session(spec: &Spec) -> Result<(), EngineError> {
    for p in &spec.clear_live {
        let expanded = expand_env(p);
        if has_glob(&expanded) {
            for m in glob::glob(&expanded).map_err(|e| EngineError::Other(e.to_string()))?.flatten() {
                rm_rf(&m);
            }
        } else {
            rm_rf(Path::new(&expanded));
        }
    }
    for item in &spec.login_items {
        if let LoginItem::Cred { target, .. } = item {
            switcher::delete_credential(target)?;
        }
    }
    Ok(())
}

// ---------- switch / remove / add ----------

/// Switch to the account identified by `target_uid`.
pub fn switch<F>(spec: &Spec, target_uid: &str, relaunch: bool, resolve_uid: F) -> Result<(), EngineError>
where
    F: Fn() -> Result<String, EngineError>,
{
    let cur = resolve_uid().ok();
    if let Some(c) = cur.as_deref() {
        if !c.is_empty() && c == target_uid {
            return Ok(());
        }
    }

    let ids = read_ids(spec.key);
    let target_name = ids
        .get(target_uid)
        .cloned()
        .ok_or_else(|| EngineError::NotFound(format!("account id: {}", target_uid)))?;
    check_snapshot(spec, &target_name)?;

    switcher::kill_by_names(spec.kill_names)?;
    switcher::wait_until_none(spec.kill_names, Duration::from_secs(15));

    // Freeze the outgoing session under its name, if known.
    if let Some(c) = cur.as_deref() {
        if !c.is_empty() {
            if let Some(prev_name) = ids.get(c) {
                save_current(spec, prev_name, resolve_uid)?;
            }
        }
    }

    // Wipe the live session, then restore the target account's block.
    clear_session(spec)?;

    restore(spec, &target_name)?;

    if relaunch {
        switcher::launch_with_args(&spec.exe, &spec.launch_args)?;
    }
    Ok(())
}

/// Forget an account: delete its cache and drop it from ids.json.
pub fn remove(spec: &Spec, uid: &str) -> Result<(), EngineError> {
    let mut ids = read_ids(spec.key);
    if let Some(name) = ids.remove(uid) {
        rm_rf(&cache_root(spec.key, &name));
    }
    write_ids(spec.key, &ids)?;
    Ok(())
}

/// "Add new account": close the client, snapshot the current session (so
/// signing out never loses an account), wipe the live session so the launcher
/// shows a fresh login screen, then relaunch it. The user signs in themselves;
/// a later save captures the new session.
///
/// `snapshot_session` returns `Some((uid, display_name))` for the currently
/// signed-in account, or `None` when there is no live session (or the platform
/// cannot name one). Errors from a failed snapshot abort the wipe — a sign-out
/// must never destroy a session we failed to preserve.
pub fn add_new<F>(spec: &Spec, relaunch: bool, snapshot_session: F) -> Result<(), EngineError>
where
    F: Fn() -> Option<(String, String)>,
{
    switcher::kill_by_names(spec.kill_names)?;
    switcher::wait_until_none(spec.kill_names, Duration::from_secs(15));

    if let Some((uid, name)) = snapshot_session() {
        save_current(spec, &name, || Ok(uid.clone()))?;
    }

    clear_session(spec)?;
    if relaunch {
        switcher::launch_with_args(&spec.exe, &spec.launch_args)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs against a throwaway %AppData% and a throwaway credential.
    #[test]
    fn switch_round_trip() {
        let root = std::env::temp_dir().join(format!("accswitch-test-{}", std::process::id()));
        std::env::set_var("AppData", root.join("appdata"));
        let live = root.join("auth.json");
        let target = format!("accswitch-test-{}", std::process::id());
        fs::create_dir_all(&root).unwrap();
        let path = live.to_string_lossy().into_owned();
        let spec = Spec {
            key: "test",
            kill_names: &[],
            exe: String::new(),
            launch_args: vec![],
            login_items: vec![
                LoginItem::Path { live: path.clone(), cache_rel: "auth.json".into(), required: true },
                LoginItem::Cred { target: target.clone(), user: "u".into(), cache_rel: "cred".into() },
            ],
            clear_live: vec![path],
        };
        let uid = || Ok(fs::read_to_string(&live)?);

        // A keeps its token in Credential Manager, B does not.
        fs::write(&live, "A").unwrap();
        switcher::write_credential(&target, "u", b"secret-a").unwrap();
        save_current(&spec, "Same.", uid).unwrap();
        let cached = fs::read(cache_root("test", "Same.").join("cred")).unwrap();
        assert!(!cached.windows(8).any(|w| w == b"secret-a"), "token stored in plaintext");

        fs::write(&live, "B").unwrap();
        switcher::delete_credential(&target).unwrap();
        assert!(save_current(&spec, "same", uid).is_err(), "must not overwrite A's snapshot");
        save_current(&spec, "b", uid).unwrap();

        switch(&spec, "A", false, uid).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), "A");
        assert_eq!(switcher::read_credential(&target).unwrap().unwrap(), b"secret-a");

        switch(&spec, "B", false, uid).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), "B");
        assert!(switcher::read_credential(&target).unwrap().is_none(), "A's token leaked into B");

        // An outdated snapshot must leave the live session alone.
        fs::remove_file(cache_root("test", "Same.").join("auth.json")).unwrap();
        assert!(switch(&spec, "A", false, uid).is_err());
        assert_eq!(fs::read_to_string(&live).unwrap(), "B");

        assert_eq!(sanitize_name(".."), "_");
        fs::remove_dir_all(&root).unwrap();
    }
}
