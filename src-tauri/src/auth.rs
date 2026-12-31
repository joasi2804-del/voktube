//! Official Google OAuth 2.0 sign-in for the YouTube account.
//!
//! Flow: Authorization Code + PKCE (S256) for a "Desktop app" OAuth client.
//! The system browser performs the sign-in; Google redirects to a temporary
//! loopback listener on 127.0.0.1, the code is exchanged for tokens and the
//! refresh token is kept in the local SQLite database. No password ever passes
//! through the application.

use crate::db::Db;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// `youtube.readonly` — чтение подписок, плейлистов, канала.
/// `youtube.force-ssl` — подписка/отписка от канала (и другие write-операции).
/// Нативный Watch Later ("Смотреть позже") YouTube через API недоступен, поэтому
/// локальный список остаётся в приложении.
pub const SCOPES: &str = "https://www.googleapis.com/auth/youtube.readonly https://www.googleapis.com/auth/youtube.force-ssl";

const KEY_CLIENT_ID: &str = "google_client_id";
const KEY_CLIENT_SECRET: &str = "google_client_secret";
const KEY_REFRESH: &str = "google_refresh_token";
const KEY_ACCESS: &str = "google_access_token";
const KEY_EXPIRES: &str = "google_expires_at";
const KEY_ACCOUNT: &str = "google_account";

static SIGN_IN_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Account {
    pub channel_id: String,
    pub title: String,
    pub thumbnail: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct AuthStatus {
    pub configured: bool,
    pub signed_in: bool,
    pub client_id: String,
    pub has_secret: bool,
    pub account: Option<Account>,
    pub scopes: String,
}

struct FlagGuard(&'static AtomicBool);

impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn status(db: &Db) -> AuthStatus {
    let client_id = db.auth_get(KEY_CLIENT_ID).ok().flatten().unwrap_or_default();
    let has_secret = db
        .auth_get(KEY_CLIENT_SECRET)
        .ok()
        .flatten()
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let refresh = db.auth_get(KEY_REFRESH).ok().flatten().unwrap_or_default();
    let account = db
        .auth_get(KEY_ACCOUNT)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Account>(&raw).ok());
    AuthStatus {
        configured: !client_id.is_empty() && has_secret,
        signed_in: !refresh.is_empty() && account.is_some(),
        client_id,
        has_secret,
        account,
        scopes: SCOPES.to_string(),
    }
}

fn clear_tokens(db: &Db) {
    for key in [KEY_REFRESH, KEY_ACCESS, KEY_EXPIRES, KEY_ACCOUNT] {
        let _ = db.auth_delete(key);
    }
}

/// Stores the OAuth client credentials. Changing the client invalidates the
/// existing session, because refresh tokens are bound to the client id.
pub fn set_client(db: &Db, client_id: &str, client_secret: Option<&str>) -> Result<AuthStatus, String> {
    let id = client_id.trim();
    if id.is_empty() {
        return Err("Укажите Client ID".to_string());
    }
    let previous = db.auth_get(KEY_CLIENT_ID)?.unwrap_or_default();
    if !previous.is_empty() && previous != id {
        clear_tokens(db);
    }
    db.auth_set(KEY_CLIENT_ID, id)?;
    if let Some(secret) = client_secret {
        let secret = secret.trim();
        if !secret.is_empty() {
            db.auth_set(KEY_CLIENT_SECRET, secret)?;
        }
    }
    let has_secret = !db.auth_get(KEY_CLIENT_SECRET)?.unwrap_or_default().is_empty();
    if !has_secret {
        return Err("Укажите Client secret".to_string());
    }
    Ok(status(db))
}

/// Runs the interactive OAuth flow. Opens the system browser and waits (up to
/// 5 minutes) for Google to redirect back to the temporary loopback listener.
pub async fn sign_in(db: &Db) -> Result<AuthStatus, String> {
    let client_id = db.auth_get(KEY_CLIENT_ID)?.unwrap_or_default();
    let client_secret = db.auth_get(KEY_CLIENT_SECRET)?.unwrap_or_default();
    if client_id.is_empty() || client_secret.is_empty() {
        return Err("Сначала укажите Client ID и Client secret Google OAuth-клиента".to_string());
    }
    if SIGN_IN_ACTIVE.swap(true, Ordering::SeqCst) {
        return Err("Вход уже выполняется — завершите его в открывшемся браузере".to_string());
    }
    let _guard = FlagGuard(&SIGN_IN_ACTIVE);

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Не удалось запустить локальный сервер для входа: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Не удалось определить порт локального сервера: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}");
    let state_token = random_token(24);
    let verifier = random_token(48);
    let challenge = pkce_challenge(&verifier);

    let auth_url = format!(
        "{AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&include_granted_scopes=true&state={}&code_challenge={}&code_challenge_method=S256",
        encode(&client_id),
        encode(&redirect_uri),
        encode(SCOPES),
        encode(&state_token),
        encode(&challenge)
    );

    open_browser(&auth_url)?;

    let expected_state = state_token;
    let code = tauri::async_runtime::spawn_blocking(move || {
        wait_for_code(listener, &expected_state, Duration::from_secs(300))
    })
    .await
    .map_err(|e| format!("Ошибка ожидания входа: {e}"))??;

    let form = [
        ("code", code.as_str()),
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("grant_type", "authorization_code"),
        ("code_verifier", verifier.as_str()),
    ];
    let token = request_token(&form)
        .await
        .map_err(|e| format!("Не удалось получить токен Google: {e}"))?;
    save_token_response(db, &token)?;

    if db.auth_get(KEY_REFRESH)?.unwrap_or_default().is_empty() {
        clear_tokens(db);
        return Err("Google не выдал refresh_token. Отзовите доступ vokTube в настройках аккаунта Google и войдите снова.".to_string());
    }

    match crate::google::fetch_account(db).await {
        Ok(account) => {
            let raw = serde_json::to_string(&account).map_err(|e| e.to_string())?;
            db.auth_set(KEY_ACCOUNT, &raw)?;
            Ok(status(db))
        }
        Err(e) => {
            clear_tokens(db);
            Err(format!("Не удалось получить данные канала YouTube: {e}"))
        }
    }
}

/// Revokes the refresh token at Google (best effort) and forgets all tokens.
pub async fn sign_out(db: &Db) -> Result<(), String> {
    let refresh = db.auth_get(KEY_REFRESH)?.unwrap_or_default();
    if !refresh.is_empty() {
        let body = encode_form(&[("token", refresh.as_str())]);
        let _ = crate::yt::client()
            .post(REVOKE_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await;
    }
    clear_tokens(db);
    Ok(())
}

/// Returns a valid access token, refreshing it through the stored refresh token
/// when it expired (or when `force_refresh` is set after a 401 response).
pub async fn access_token(db: &Db, force_refresh: bool) -> Result<String, String> {
    let refresh = db.auth_get(KEY_REFRESH)?.unwrap_or_default();
    if refresh.is_empty() {
        return Err("Аккаунт Google не подключён. Войдите в Настройках.".to_string());
    }
    let access = db.auth_get(KEY_ACCESS)?.unwrap_or_default();
    let expires: i64 = db
        .auth_get(KEY_EXPIRES)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !force_refresh && !access.is_empty() && now() < expires - 30 {
        return Ok(access);
    }

    let client_id = db.auth_get(KEY_CLIENT_ID)?.unwrap_or_default();
    let client_secret = db.auth_get(KEY_CLIENT_SECRET)?.unwrap_or_default();
    let form = [
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
        ("refresh_token", refresh.as_str()),
        ("grant_type", "refresh_token"),
    ];
    match request_token(&form).await {
        Ok(token) => {
            save_token_response(db, &token)?;
            token
                .get("access_token")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| "Google не вернул access_token".to_string())
        }
        Err(e) => {
            if e.contains("invalid_grant") || e.contains("invalid_client") || e.contains("unauthorized_client") {
                clear_tokens(db);
                return Err(
                    "Сессия Google истекла или доступ отозван — войдите снова в Настройках."
                        .to_string(),
                );
            }
            Err(format!("Не удалось обновить токен Google: {e}"))
        }
    }
}

fn save_token_response(db: &Db, token: &Value) -> Result<(), String> {
    let access = token
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Google не вернул access_token".to_string())?;
    let expires_in = token
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .unwrap_or(3600);
    db.auth_set(KEY_ACCESS, access)?;
    db.auth_set(KEY_EXPIRES, &(now() + expires_in).to_string())?;
    if let Some(refresh) = token.get("refresh_token").and_then(|v| v.as_str()) {
        if !refresh.is_empty() {
            db.auth_set(KEY_REFRESH, refresh)?;
        }
    }
    Ok(())
}

async fn request_token(form: &[(&str, &str)]) -> Result<Value, String> {
    let resp = crate::yt::client()
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(form))
        .send()
        .await
        .map_err(|e| format!("Нет связи с Google: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_str(&text)
        .map_err(|_| format!("Некорректный ответ Google ({})", status.as_u16()))?;
    if !status.is_success() {
        let error = json.get("error").and_then(|v| v.as_str()).unwrap_or("token_error");
        let description = json
            .get("error_description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return Err(format!("{error}: {description}"));
    }
    Ok(json)
}

fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buffer)
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
pub(crate) fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 2);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => {
                out.push('%');
                out.push_str(&format!("{other:02X}"));
            }
        }
    }
    out
}

fn encode_form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(byte);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            map.insert(decode(key), decode(value));
        }
    }
    map
}

fn open_browser(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    Ok(())
}

fn respond(stream: &mut TcpStream, body: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn page(title: &str, text: &str, ok: bool) -> String {
    let accent = if ok { "#ff5b49" } else { "#e5484d" };
    format!(
        "<!doctype html><html lang=\"ru\"><head><meta charset=\"utf-8\"><title>vokTube</title></head>\
         <body style=\"margin:0;min-height:100vh;display:grid;place-items:center;background:#0c0c0e;color:#f3f1ed;font-family:'Segoe UI',system-ui,sans-serif\">\
         <div style=\"max-width:440px;padding:32px;text-align:center\">\
         <div style=\"width:46px;height:46px;margin:0 auto 18px;border-radius:14px;background:rgba(255,91,73,.14);display:grid;place-items:center\">\
         <svg width=\"20\" height=\"20\" viewBox=\"0 0 24 24\" fill=\"{accent}\"><path d=\"M8.4 5.4v13.2L19.4 12z\"/></svg></div>\
         <h1 style=\"margin:0 0 10px;font-size:21px;font-weight:650;letter-spacing:-.01em\">{}</h1>\
         <p style=\"margin:0;font-size:14px;line-height:1.6;color:#b9b6af\">{}</p></div></body></html>",
        escape_html(title),
        escape_html(text)
    )
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Accepts loopback connections until Google redirects with `code` and `state`.
fn wait_for_code(listener: TcpListener, expected_state: &str, timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Не удалось настроить локальный сервер: {e}"))?;

    loop {
        if Instant::now() >= deadline {
            return Err("Время ожидания входа истекло (5 минут). Попробуйте снова.".to_string());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut buffer = [0u8; 16384];
                let read = stream.read(&mut buffer).unwrap_or(0);
                if read == 0 {
                    continue;
                }
                let request = String::from_utf8_lossy(&buffer[..read]);
                let first_line = request.lines().next().unwrap_or("");
                let target = first_line.split_whitespace().nth(1).unwrap_or("");
                let query = target.split('?').nth(1).unwrap_or("");
                if query.is_empty() && target != "/" {
                    // favicon.ico or other browser noise
                    respond(&mut stream, &page("vokTube", "Ожидание подтверждения входа…", true));
                    continue;
                }
                let params = parse_query(query);
                if let Some(error) = params.get("error") {
                    let text = if error == "access_denied" {
                        "Доступ к аккаунту Google не был предоставлен. Можно закрыть эту вкладку."
                    } else {
                        "Google отклонил вход. Можно закрыть эту вкладку и попробовать снова."
                    };
                    respond(&mut stream, &page("Вход отменён", text, false));
                    return Err(if error == "access_denied" {
                        "Доступ не предоставлен".to_string()
                    } else {
                        format!("Google вернул ошибку: {error}")
                    });
                }
                if let Some(code) = params.get("code") {
                    let state_ok = params
                        .get("state")
                        .map(|state| state == expected_state)
                        .unwrap_or(false);
                    if state_ok {
                        respond(
                            &mut stream,
                            &page(
                                "Готово",
                                "vokTube подключён к вашему аккаунту Google. Эту вкладку можно закрыть и вернуться в приложение.",
                                true,
                            ),
                        );
                        return Ok(code.clone());
                    }
                    respond(
                        &mut stream,
                        &page("Ошибка", "Проверка безопасности входа не пройдена. Закройте вкладку и попробуйте снова.", false),
                    );
                    return Err("Проверка безопасности OAuth (state) не пройдена".to_string());
                }
                respond(&mut stream, &page("vokTube", "Ожидание подтверждения входа…", true));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(error) => return Err(format!("Ошибка локального сервера: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_oauth_callback_query() {
        let params = parse_query("code=4%2F0Aff%2Bx&state=abc123&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube.readonly");
        assert_eq!(params.get("code").map(String::as_str), Some("4/0Aff+x"));
        assert_eq!(params.get("state").map(String::as_str), Some("abc123"));
        assert_eq!(
            params.get("scope").map(String::as_str),
            Some("https://www.googleapis.com/auth/youtube.readonly")
        );
        assert_eq!(parse_query("error=access_denied").get("error").map(String::as_str), Some("access_denied"));
    }

    #[test]
    fn encodes_and_encodes_back() {
        assert_eq!(encode("a b/c:d"), "a%20b%2Fc%3Ad");
        assert_eq!(encode("https://www.googleapis.com/auth/youtube.readonly"), "https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube.readonly");
        assert_eq!(decode("a%20b%2Fc%3Ad+e"), "a b/c:d e");
    }

    #[test]
    fn pkce_verifier_is_url_safe() {
        let verifier = random_token(48);
        assert!(verifier.len() >= 64);
        assert!(verifier.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        let challenge = pkce_challenge(&verifier);
        assert_eq!(challenge.len(), 43);
        assert_ne!(challenge, verifier);
    }

    #[test]
    fn loopback_server_accepts_valid_callback() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            wait_for_code(listener, "good-state", Duration::from_secs(10))
        });
        let mut stream = TcpStream::connect(address).unwrap();
        std::io::Write::write_all(
            &mut stream,
            b"GET /?code=abc123&state=good-state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
        let mut response = String::new();
        let _ = std::io::Read::read_to_string(&mut stream, &mut response);
        assert!(response.contains("Готово"), "unexpected page: {response}");
        assert_eq!(server.join().unwrap(), Ok("abc123".to_string()));
    }

    #[test]
    fn loopback_server_rejects_wrong_state() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            wait_for_code(listener, "good-state", Duration::from_secs(10))
        });
        let mut stream = TcpStream::connect(address).unwrap();
        std::io::Write::write_all(
            &mut stream,
            b"GET /?code=abc123&state=evil HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
        let mut response = String::new();
        let _ = std::io::Read::read_to_string(&mut stream, &mut response);
        let result = server.join().unwrap();
        assert!(result.is_err(), "wrong state must be rejected");
    }

    #[test]
    fn loopback_server_reports_access_denied() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            wait_for_code(listener, "good-state", Duration::from_secs(10))
        });
        let mut stream = TcpStream::connect(address).unwrap();
        std::io::Write::write_all(
            &mut stream,
            b"GET /?error=access_denied&state=good-state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
        let mut response = String::new();
        let _ = std::io::Read::read_to_string(&mut stream, &mut response);
        assert!(response.contains("Вход отменён"));
        assert_eq!(server.join().unwrap(), Err("Доступ не предоставлен".to_string()));
    }
}
