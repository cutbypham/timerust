use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};

use crate::{JsonlLogger, LogEntry, now_ts_and_date};

pub const BRIDGE_PORT: u16 = 47621;
const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_HEADER_BYTES: usize = 8 * 1024;

#[derive(Deserialize)]
struct ChromeEventPayload {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    audible: Option<bool>,
    #[serde(default)]
    muted: Option<bool>,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    grouped: Option<bool>,
    #[serde(default)]
    tabs: Option<u32>,
    #[serde(default)]
    win_state: Option<String>,
}

pub fn load_or_create_token(log_dir: &Path) -> std::io::Result<String> {
    let token_path = log_dir.join("token.txt");
    if let Ok(existing) = fs::read_to_string(&token_path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return Ok(trimmed.to_owned());
        }
    }
    let mut bytes = [0u8; 32];
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(std::io::Error::other(format!("BCryptGenRandom failed: {status}")));
    }
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    fs::write(&token_path, format!("{hex}\n"))?;
    Ok(hex)
}

pub fn spawn_bridge(logger: Arc<Mutex<JsonlLogger>>, token: String) {
    let addr = format!("127.0.0.1:{BRIDGE_PORT}");
    let Ok(listener) = TcpListener::bind(&addr) else {
        return;
    };
    let last_chrome = Arc::new(Mutex::new((String::new(), String::new())));

    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let logger = Arc::clone(&logger);
            let token = token.clone();
            let last_chrome = Arc::clone(&last_chrome);
            handle_connection(stream, &logger, &token, &last_chrome);
        }
    });
}

fn handle_connection(
    mut stream: TcpStream,
    logger: &Arc<Mutex<JsonlLogger>>,
    token: &str,
    last_chrome: &Arc<Mutex<(String, String)>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let Some((method, path, headers, body)) = read_http_request(&mut stream) else {
        return;
    };

    let origin = headers.get("origin").map(String::as_str);
    let cors_origin = origin.filter(|o| o.starts_with("chrome-extension://"));

    if method == "OPTIONS" && path == "/event" {
        if cors_origin.is_some() {
            send_response(&mut stream, "204 No Content", "text/plain", "", cors_origin);
        } else {
            send_response(&mut stream, "403 Forbidden", "text/plain", "forbidden origin", None);
        }
        return;
    }

    if method == "GET" && path == "/health" {
        let payload = format!(r#"{{"ok":true,"version":"{}"}}"#, env!("CARGO_PKG_VERSION"));
        send_response(&mut stream, "200 OK", "application/json", &payload, cors_origin);
        return;
    }

    if method == "POST" && path == "/event" {
        if let Some(o) = origin {
            if !o.starts_with("chrome-extension://") {
                send_response(&mut stream, "403 Forbidden", "text/plain", "forbidden origin", None);
                return;
            }
        }
        let provided = headers
            .get("x-timerust-token")
            .map(|s| s.trim())
            .unwrap_or("");
        if !constant_time_eq(provided.as_bytes(), token.as_bytes()) {
            send_response(&mut stream, "401 Unauthorized", "text/plain", "invalid token", cors_origin);
            return;
        }
        let Ok(event) = serde_json::from_slice::<ChromeEventPayload>(&body) else {
            send_response(&mut stream, "400 Bad Request", "text/plain", "invalid json", cors_origin);
            return;
        };

        let Some((domain, clean_url)) = sanitize_url(&event.url) else {
            send_response(&mut stream, "204 No Content", "text/plain", "", cors_origin);
            return;
        };

        let win_state = event
            .win_state
            .as_deref()
            .filter(|s| matches!(*s, "fullscreen" | "maximized"));
        let dedupe_key = format!(
            "{}|{}|{}|{}|{}|{}|{}",
            clean_url,
            event.audible.unwrap_or(false),
            event.muted.unwrap_or(false),
            event.pinned.unwrap_or(false),
            event.grouped.unwrap_or(false),
            event.tabs.unwrap_or(0),
            win_state.unwrap_or("")
        );
        let mut prev = last_chrome.lock().unwrap_or_else(|e| e.into_inner());
        if prev.0 != dedupe_key || prev.1 != event.title {
            prev.0 = dedupe_key;
            prev.1 = event.title.clone();
            drop(prev);

            let (ts, date) = now_ts_and_date();
            if let Ok(mut guard) = logger.lock() {
                guard.write_entry(
                    LogEntry::Chrome {
                        ts: &ts,
                        domain: &domain,
                        url: &clean_url,
                        title: &event.title,
                        audible: event.audible.filter(|&b| b),
                        muted: event.muted.filter(|&b| b),
                        pinned: event.pinned.filter(|&b| b),
                        grouped: event.grouped.filter(|&b| b),
                        tabs: event.tabs,
                        win_state,
                    },
                    &date,
                );
            }
        }
        send_response(&mut stream, "204 No Content", "text/plain", "", cors_origin);
        return;
    }

    send_response(&mut stream, "404 Not Found", "text/plain", "not found", cors_origin);
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return None;
        }
    };

    let header_str = std::str::from_utf8(&buf[..header_end]).ok()?;
    let mut lines = header_str.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let path = parts.next()?.split('?').next()?.to_owned();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_len > MAX_BODY_BYTES {
        return None;
    }

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);

    Some((method, path, headers, body))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Strips query strings and fragments (`?`, `#`) and ignores non-http(s) URLs.
fn sanitize_url(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host = rest
        .split(['/', '?', '#'])
        .next()?
        .split('@')
        .next_back()?
        .split(':')
        .next()?
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let clean_url = trimmed.split(['?', '#']).next()?.to_owned();
    Some((host, clean_url))
}

fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
    cors_origin: Option<&str>,
) {
    let mut resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(origin) = cors_origin {
        resp.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Methods: POST, GET, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, X-TimeRust-Token\r\n"
        ));
    }
    resp.push_str("\r\n");
    resp.push_str(body);
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}
