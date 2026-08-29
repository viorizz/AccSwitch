//! Read-only access to Discord's Local Storage LevelDB to extract the current
//! account identity (id, username, avatar). Discord stores this under the
//! `_https://discord.comMultiAccountStore` key as JSON: `state.users[0]`.
//!
//! The live database is locked while Discord runs, so we copy the folder to a
//! temp directory and open the copy. Reading never touches credentials — only
//! the public user id / name / avatar reference that the client itself caches.

use std::fs;
use std::path::PathBuf;

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiscordIdentity {
    pub id: String,
    pub username: String,
    pub avatar: String,
}

fn db_path() -> PathBuf {
    let appdata = std::env::var("AppData").unwrap_or_default();
    PathBuf::from(appdata)
        .join("discord")
        .join("Local Storage")
        .join("leveldb")
}

/// Copy a directory tree (best-effort), used to snapshot the live leveldb so we
/// can open it without contending Discord's lock.
fn copy_dir(src: &PathBuf, dst: &PathBuf) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Read the current Discord identity from the live Local Storage. Returns
/// `None` if Discord is not signed in, not installed, or the value can't be read.
pub fn read_identity() -> Option<DiscordIdentity> {
    let live = db_path();
    if !live.is_dir() {
        return None;
    }

    // Work on a temp copy so we never fight Discord's LOCK file.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("accswitch-dsc-{}", stamp));
    if copy_dir(&live, &tmp).is_err() {
        return None;
    }

    let result = read_from_dir(&tmp);
    let _ = fs::remove_dir_all(&tmp);
    result
}

fn read_from_dir(dir: &PathBuf) -> Option<DiscordIdentity> {
    let mut opts = rusty_leveldb::Options::default();
    opts.create_if_missing = false;
    let mut db = rusty_leveldb::DB::open(dir, opts).ok()?;

    // Scan for the MultiAccountStore key. Chrome prefixes keys with control
    // bytes, so match case-insensitively after stripping non-printables.
    use rusty_leveldb::LdbIterator;
    let mut iter = db.new_iter().ok()?;
    let mut best: Option<Vec<u8>> = None;
    while let Some((k, v)) = iter.next() {
        let knorm: String = k
            .iter()
            .filter(|&&b| b >= 0x20 && b != 0x7f)
            .map(|&b| (b as char).to_ascii_lowercase())
            .collect();
        if knorm.contains("multiaccountstore") {
            best = Some(v);
        }
    }

    let raw = best?;
    parse_identity(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_underscore_state_payload() {
        // Shape observed in Discord 1.0.9255 (Aug 2026): `_state` + `_version`.
        let raw = br#"{"_state":{"users":[{"id":"359026729500803082","avatar":"abc123","username":"viorise","discriminator":"0","tokenStatus":2,"pushSyncState":null}],"canUseMobile":false},"_version":1}"#;
        let id = parse_identity(raw).expect("should parse");
        assert_eq!(id.id, "359026729500803082");
        assert_eq!(id.username, "viorise");
        assert_eq!(id.avatar, "abc123");
    }

    #[test]
    fn parses_legacy_plain_state_payload() {
        let raw = br#"{"state":{"users":[{"id":"123","username":"legacy","avatar":""}]}}"#;
        let id = parse_identity(raw).expect("should parse");
        assert_eq!(id.id, "123");
        assert_eq!(id.username, "legacy");
    }

    #[test]
    fn rejects_payload_without_users() {
        let raw = br#"{"_state":{},"_version":1}"#;
        assert!(parse_identity(raw).is_none());
    }

    #[test]
    fn rejects_user_with_empty_id() {
        let raw = br#"{"_state":{"users":[{"id":"","username":"x"}]}}"#;
        assert!(parse_identity(raw).is_none());
    }

    /// Diagnostic against this machine's live Discord install. Discord may be
    /// running; the reader works on a temp copy. Run with:
    /// `cargo test -p accswitch --lib -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reads_live_identity() {
        let id = read_identity();
        println!("live identity: {id:?}");
        assert!(id.is_some(), "no live Discord session found");
    }
}

fn parse_identity(raw: &[u8]) -> Option<DiscordIdentity> {
    // Chrome may store the value verbatim (UTF-8 JSON) or with a leading type
    // byte. Try a few offsets until JSON parses.
    for skip in 0..=2 {
        if raw.len() <= skip {
            break;
        }
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw[skip..]) {
            // Newer Discord builds prefix their Flux-store payloads with an
            // underscore (`_state`, alongside `_version`); older ones used a
            // bare `state`. Accept either.
            let state = val.get("_state").or_else(|| val.get("state"))?;
            let user = state.get("users")?.get(0)?;
            let id = user.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() {
                return None;
            }
            return Some(DiscordIdentity {
                id,
                username: user.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                avatar: user.get("avatar").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    None
}
