//! Loopback (127.0.0.1) control API. Opt-in via Settings; when running it lets
//! trusted local tools — the AccSwitch Stream Deck plugin — list accounts and
//! trigger switches while AccSwitch sits in the tray.
//!
//! Bound to loopback only and bearer-token authenticated. The token + actual
//! port are written to a discovery file (`remote.json`) in the app data dir so
//! the plugin can find and authorize itself.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::Deserialize;
use tauri::{Emitter, Manager};

use crate::state::RemoteInfo;

/// Owning handle for a running server. Dropping does NOT stop it; call
/// [`ServerHandle::shutdown`] to release the port.
pub struct ServerHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    /// Signal the accept loop to exit and wait for it (and its workers) to finish.
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Bind the loopback listener and begin serving. `port == 0` lets the OS choose.
/// Returns the server handle plus the discovery info (real port + token).
pub fn start(app: tauri::AppHandle, port: u16) -> Result<(ServerHandle, RemoteInfo), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(crate::err_str)?;
    listener
        .set_nonblocking(true)
        .map_err(crate::err_str)?;
    let actual_port = listener
        .local_addr()
        .map_err(crate::err_str)?
        .port();
    let token = gen_token();
    let token_arc = Arc::new(token.clone());

    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = stop.clone();
    let token_t = token_arc.clone();
    let app_t = app.clone();

    let handle = thread::Builder::new()
        .name("accswitch-remote".into())
        .spawn(move || {
            while !stop_t.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let app = app_t.clone();
                        let token = token_t.clone();
                        thread::spawn(move || handle_conn(stream, &token, &app));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(40));
                    }
                    Err(_) => break,
                }
            }
        })
        .map_err(crate::err_str)?;

    let info = RemoteInfo {
        enabled: true,
        port: actual_port,
        token,
        pid: std::process::id(),
        version: app.package_info().version.to_string(),
    };
    Ok((ServerHandle { stop, thread: Some(handle) }, info))
}

// ---------- request handling ----------

fn handle_conn(mut stream: TcpStream, token: &Arc<String>, app: &tauri::AppHandle) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    // Read request headers + body, capped at 256 KB.
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    while header_end.is_none() {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(i) = window_index(&buf, b"\r\n\r\n") {
                    header_end = Some(i + 4);
                }
                if buf.len() > 262_144 {
                    respond(&mut stream, 413, r#"{"error":"payload too large"}"#);
                    return;
                }
            }
            Err(_) => break,
        }
    }
    let header_end = match header_end {
        Some(i) => i,
        None => return,
    };

    let head = std::str::from_utf8(&buf[..header_end]).unwrap_or("");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut rl = request_line.split_whitespace();
    let method = rl.next().unwrap_or("");
    let target = rl.next().unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut content_length: usize = 0;
    let mut auth_ok = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "authorization" {
                let supplied = val.strip_prefix("Bearer").unwrap_or(val).trim();
                if !supplied.is_empty() && supplied == token.as_str() {
                    auth_ok = true;
                }
            }
        }
    }

    let body_end = header_end.saturating_add(content_length);
    let body_bytes: &[u8] = if buf.len() >= body_end {
        &buf[header_end..body_end]
    } else {
        &buf[header_end..]
    };
    let body_str = std::str::from_utf8(body_bytes).unwrap_or("");

    if !auth_ok {
        respond(&mut stream, 401, r#"{"error":"unauthorized"}"#);
        return;
    }

    let (code, body) = route(app, method, path, query, body_str);
    respond(&mut stream, code, &body);
}

/// Dispatch an authenticated request to a handler, returning `(status, json)`.
fn route(
    app: &tauri::AppHandle,
    method: &str,
    path: &str,
    query: &str,
    body: &str,
) -> (u16, String) {
    match (method, path) {
        ("GET", "/health") => (200, health_json(app)),
        ("GET", "/accounts") => match accounts_json() {
            Ok(v) => (200, v),
            Err(e) => (500, err_obj(&e)),
        },
        ("POST", "/switch") => switch(app, body),
        ("POST", "/show") => show_panel(app, body),
        ("GET", "/switch") => switch(app, &query_to_body(query)), // convenience
        _ => (404, r#"{"error":"not found"}"#.into()),
    }
}

fn health_json(app: &tauri::AppHandle) -> String {
    let v = app.package_info().version.to_string();
    let platforms: &[&str] = if cfg!(feature = "discord") {
        &["steam", "epic", "discord"]
    } else {
        &["steam", "epic"]
    };
    format!(
        r#"{{"ok":true,"version":"{}","platforms":{}}}"#,
        v,
        serde_json::to_string(platforms).unwrap_or_else(|_| r#"["steam","epic"]"#.into())
    )
}

fn accounts_json() -> Result<String, String> {
    let steam = crate::platforms::steam::list_accounts().unwrap_or_default();
    let epic = crate::platforms::epic::list_accounts().unwrap_or_default();
    #[cfg_attr(not(feature = "discord"), allow(unused_mut))]
    let mut map = serde_json::json!({
        "steam": steam,
        "epic": epic,
    });
    #[cfg(feature = "discord")]
    {
        map["discord"] =
            serde_json::json!(crate::platforms::discord::list_accounts().unwrap_or_default());
    }
    map.to_string().pipe(Ok)
}

#[derive(Deserialize)]
struct SwitchBody {
    platform: String,
    id: String,
    #[serde(default)]
    relaunch: bool,
}

fn switch(app: &tauri::AppHandle, body: &str) -> (u16, String) {
    let parsed: SwitchBody = match serde_json::from_str(body) {
        Ok(b) => b,
        Err(e) => return (400, err_obj(&format!("bad body: {e}"))),
    };
    let res = match parsed.platform.as_str() {
        "steam" => crate::platforms::steam::switch(&parsed.id, parsed.relaunch).map_err(crate::err_str),
        "epic" => crate::platforms::epic::switch(&parsed.id, parsed.relaunch).map_err(crate::err_str),
        #[cfg(feature = "discord")]
        "discord" => crate::platforms::discord::switch(&parsed.id, parsed.relaunch).map_err(crate::err_str),
        other => Err(format!("unknown platform \"{other}\"")),
    };
    match res {
        Ok(()) => {
            // Tell the webview (if visible) to refresh, so chips reflect the swap.
            let _ = app.emit("remote-refresh", ());
            (200, r#"{"ok":true}"#.into())
        }
        Err(e) => (500, err_obj(&e)),
    }
}

#[derive(Deserialize)]
struct ShowBody {
    #[serde(default)]
    visible: Option<bool>,
}

fn show_panel(app: &tauri::AppHandle, body: &str) -> (u16, String) {
    // Body is optional; empty body means "toggle".
    let visible = if body.trim().is_empty() {
        None
    } else {
        match serde_json::from_str::<ShowBody>(body) {
            Ok(b) => b.visible,
            Err(_) => None,
        }
    };
    set_panel(app, visible);
    (200, r#"{"ok":true}"#.into())
}

pub fn set_panel(app: &tauri::AppHandle, force: Option<bool>) {
    if let Some(w) = app.get_webview_window("main") {
        let want = force.unwrap_or_else(|| !w.is_visible().unwrap_or(false));
        if want {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        } else {
            let _ = w.hide();
        }
    }
}

// ---------- small helpers ----------

fn gen_token() -> String {
    let mut buf = [0u8; 32];
    let _ = getrandom::getrandom(&mut buf);
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

fn window_index(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn err_obj(msg: &str) -> String {
    serde_json::json!({ "error": msg }).to_string()
}

fn query_to_body(query: &str) -> String {
    // Tiny URL-encoded → JSON converter for the GET /switch convenience path.
    let mut platform = String::new();
    let mut id = String::new();
    let mut relaunch = false;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let val = url_decode(v);
            match k {
                "platform" => platform = val,
                "id" => id = val,
                "relaunch" => relaunch = val == "1" || val.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }
    serde_json::json!({ "platform": platform, "id": id, "relaunch": relaunch }).to_string()
}

fn url_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut bytes = s.as_bytes().iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'+' => out.push(' '),
            b'%' => {
                let h = bytes.next().copied();
                let l = bytes.next().copied();
                if let (Some(hi), Some(lo)) = (h, l) {
                    if let Ok(byte) = u8::from_str_radix(&format!("{}{}", hi as char, lo as char), 16) {
                        out.push(byte as char);
                        continue;
                    }
                }
                out.push('%');
            }
            _ => out.push(b as char),
        }
    }
    out
}

fn respond(stream: &mut TcpStream, code: u16, body: &str) {
    let reason = status_text(code);
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\n\r\n",
        code, reason, body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

// `pipe` ergonomics so `accounts_json` reads cleanly.
trait Pipe: Sized {
    fn pipe<F: Fn(Self) -> B, B>(self, f: F) -> B {
        f(self)
    }
}
impl<T> Pipe for T {}
