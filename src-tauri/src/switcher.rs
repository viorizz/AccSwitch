//! Shared swap-engine primitives: process control, registry access and install
//! detection. Everything is on-demand — there is no background loop, no daemon.
//! Each platform module composes these into its own freeze/swap/unfreeze flow.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_NOT_FOUND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_ENTERPRISE,
    CRED_TYPE_GENERIC,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

use winreg::enums::*;
use winreg::RegKey;

use crate::i18n::t;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{}", t("error.io", &[("error", &.0.to_string())]))]
    Io(#[from] std::io::Error),
    #[error("{}", t("error.not_found", &[("what", .0)]))]
    NotFound(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

// ---------- process control ----------

/// Force-terminate every running process whose image name is in `names`
/// (case-insensitive). Returns the count of processes asked to terminate.
/// Best-effort: a process we cannot open (access denied) is skipped.
pub fn kill_by_names(names: &[&str]) -> Result<usize> {
    let targets: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut pids: Vec<u32> = Vec::new();

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(EngineError::Other(t("error.processes", &[])));
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = utf16_to_string(&entry.szExeFile);
                if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    let mut killed = 0usize;
    for pid in &pids {
        let opened = unsafe { OpenProcess(PROCESS_TERMINATE, 0, *pid) };
        if opened.is_null() {
            continue;
        }
        let ok = unsafe { TerminateProcess(opened, 1) };
        let _ = unsafe { CloseHandle(opened) };
        if ok != 0 {
            killed += 1;
        }
    }
    Ok(killed)
}

/// Wait until no process matching `names` remains, up to `timeout`.
pub fn wait_until_none(names: &[&str], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if matching_pids(names).is_empty() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    matching_pids(names).is_empty()
}

fn matching_pids(names: &[&str]) -> Vec<u32> {
    let targets: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut pids = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = utf16_to_string(&entry.szExeFile);
                if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    pids
}

fn utf16_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// True if any process matching `names` is running.
pub fn is_running(names: &[&str]) -> bool {
    !matching_pids(names).is_empty()
}

// ---------- process launch ----------

/// Launch an executable detached, returning immediately.
pub fn launch(exe: &Path) -> Result<()> {
    std::process::Command::new(exe)
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .spawn()
        .map_err(EngineError::Io)?;
    Ok(())
}

/// Launch an executable detached with extra arguments.
pub fn launch_with_args(exe: &str, args: &[String]) -> Result<()> {
    let exe_path = Path::new(exe);
    std::process::Command::new(exe_path)
        .args(args)
        .current_dir(exe_path.parent().unwrap_or(Path::new(".")))
        .spawn()
        .map_err(EngineError::Io)?;
    Ok(())
}

// ---------- registry ----------

/// Read a string value from HKLM, trying the 32-bit (WOW64) view first then the
/// native view. This matches how 32-bit installers (Steam) publish their paths.
pub fn read_hklm_string(path: &str, value: &str) -> Result<String> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for flags in [KEY_READ | KEY_WOW64_32KEY, KEY_READ | KEY_WOW64_64KEY] {
        if let Ok(key) = hklm.open_subkey_with_flags(path, flags) {
            if let Ok(v) = key.get_value::<String, _>(value) {
                return Ok(v);
            }
        }
    }
    Err(EngineError::NotFound(format!("HKLM\\{}:{}", path, value)))
}

/// Write a string value under HKCU\`path`. Creates the key if missing.
pub fn write_hkcu_string(path: &str, value: &str, data: &str) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(path)?;
    key.set_value(value, &data)?;
    Ok(())
}

/// Write a DWORD (u32) value under HKCU\`path`.
pub fn write_hkcu_dword(path: &str, value: &str, data: u32) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(path)?;
    key.set_value(value, &data)?;
    Ok(())
}

/// Delete a value under HKCU\`path`, if present. No error if it's missing.
pub fn delete_hkcu_value(path: &str, value: &str) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(path) {
        let _ = key.delete_value(value);
    }
    Ok(())
}

// ---------- credentials ----------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Last Win32 error, or `None` if it just means "no such credential".
fn cred_error() -> Option<EngineError> {
    let e = std::io::Error::last_os_error();
    (e.raw_os_error() != Some(ERROR_NOT_FOUND as i32)).then_some(EngineError::Io(e))
}

/// Read a generic Credential Manager entry; `None` if it doesn't exist.
pub fn read_credential(target: &str) -> Result<Option<Vec<u8>>> {
    let target = wide(target);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 {
            return cred_error().map_or(Ok(None), Err);
        }
        let c = &*cred;
        let blob = if c.CredentialBlobSize == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
        };
        CredFree(cred as *const _);
        Ok(Some(blob))
    }
}

/// Create or replace a generic Credential Manager entry.
pub fn write_credential(target: &str, user: &str, blob: &[u8]) -> Result<()> {
    let (mut target, mut user) = (wide(target), wide(user));
    unsafe {
        let mut c: CREDENTIALW = std::mem::zeroed();
        c.Type = CRED_TYPE_GENERIC;
        c.TargetName = target.as_mut_ptr();
        c.UserName = user.as_mut_ptr();
        c.CredentialBlobSize = blob.len() as u32;
        c.CredentialBlob = blob.as_ptr() as *mut u8;
        c.Persist = CRED_PERSIST_ENTERPRISE;
        if CredWriteW(&c, 0) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

/// Delete a generic Credential Manager entry. No error if it's missing.
pub fn delete_credential(target: &str) -> Result<()> {
    let target = wide(target);
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        return cred_error().map_or(Ok(()), Err);
    }
    Ok(())
}

/// Encrypt (`protect`) or decrypt bytes with the current user's DPAPI key.
pub fn dpapi(data: &[u8], protect: bool) -> Result<Vec<u8>> {
    use std::ptr::null;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        let ok = if protect {
            CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Ok(v)
    }
}

// ---------- path expansion ----------

/// Expand Windows-style `%VAR%` tokens using the process environment
/// (case-insensitive on the variable name). Unknown tokens are left as-is.
pub fn expand_env(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let Some(end) = bytes[i + 1..].iter().position(|&b| b == b'%') {
                let name = &input[i + 1..i + 1 + end];
                if let Ok(val) = std::env::var(name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
                i += 1 + end + 1;
                continue;
            }
        }
        // Copy one UTF-8 char (paths are ASCII for the env tokens, but be safe).
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Resolve the Steam install root (the folder that contains `steam.exe`).
/// Order mirrors TcNo: registry SteamPath → default `Program Files (x86)\Steam`,
/// validated by the presence of `config\loginusers.vdf`.
pub fn steam_install_root() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = [
        read_hklm_string("SOFTWARE\\Valve\\Steam", "SteamPath").ok(),
        Some(r"C:\Program Files (x86)\Steam".to_string()),
    ]
    .into_iter()
    .flatten()
    .map(PathBuf::from)
    .collect();

    for c in &candidates {
        if c.join("config").join("loginusers.vdf").is_file() {
            return Some(c.clone());
        }
    }
    // Fall back to the first candidate that at least contains steam.exe.
    for c in candidates {
        if c.join("steam.exe").is_file() {
            return Some(c);
        }
    }
    None
}

/// True if `p` contains glob metacharacters.
pub fn has_glob(p: &str) -> bool {
    p.contains('*') || p.contains('?')
}

/// Split an expanded path with possible glob into (base_dir, pattern).
pub fn split_glob(path: &str) -> (PathBuf, String) {
    let parent = Path::new(path).parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let pat = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (parent, pat)
}
