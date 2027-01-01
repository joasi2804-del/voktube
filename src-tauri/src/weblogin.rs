//! "Just sign in" flow: a dedicated WebView window with the real YouTube site.
//!
//! All Tauri webviews share the same WebView2 profile, so the Google/YouTube
//! session created in this window is stored on disk and survives restarts.
//! The cookies of that session are also reused for signed-in InnerTube
//! requests (personalised recommendations and the subscriptions feed), the
//! same way the youtube.com web client does it.

use serde::Serialize;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

const WEB_WINDOW: &str = "yt-web";
const MAIN_WINDOW: &str = "main";

#[derive(Debug, Clone, Serialize, Default)]
pub struct WebSession {
    pub signed_in: bool,
    pub window_open: bool,
}

/// Opens the YouTube window or focuses the existing one.
pub fn open(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(WEB_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    let url = Url::parse("https://www.youtube.com/").map_err(|e| e.to_string())?;
    let mut builder = WebviewWindowBuilder::new(app, WEB_WINDOW, WebviewUrl::External(url))
        .title("YouTube — аккаунт")
        .inner_size(1180.0, 800.0)
        .min_inner_size(480.0, 560.0)
        .center();
    // Same WebView2 options as the main window — otherwise creating this
    // webview fails with ERROR_INVALID_STATE (0x8007139F).
    if let Some(args) = crate::main_browser_args(app) {
        builder = builder.additional_browser_args(&args);
    }
    builder
        .build()
        .map_err(|e| format!("Не удалось открыть окно YouTube: {e}"))?;
    Ok(())
}

fn read_youtube_cookies(app: &AppHandle) -> Result<Vec<(String, String)>, String> {
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| "Главное окно не найдено".to_string())?;
    let url = Url::parse("https://www.youtube.com/").map_err(|e| e.to_string())?;
    let cookies = main
        .cookies_for_url(url)
        .map_err(|e| format!("Не удалось прочитать сессию YouTube: {e}"))?;
    Ok(cookies
        .iter()
        .map(|cookie| (cookie.name().to_string(), cookie.value().to_string()))
        .collect())
}

/// Checks the shared cookie store for a YouTube login session (`LOGIN_INFO`,
/// `SAPISID` and `__Secure-3PSID` are only issued to signed-in accounts).
pub fn session(app: &AppHandle) -> Result<WebSession, String> {
    let window_open = app.get_webview_window(WEB_WINDOW).is_some();
    let cookies = read_youtube_cookies(app)?;
    let signed_in = cookies
        .iter()
        .any(|(name, _)| matches!(name.as_str(), "LOGIN_INFO" | "SAPISID" | "__Secure-3PSID"));
    Ok(WebSession {
        signed_in,
        window_open,
    })
}

/// Cookies of the signed-in session in the shape InnerTube expects:
/// a `Cookie` header and the `SAPISID` value used for the SAPISIDHASH header.
pub fn youtube_auth(app: &AppHandle) -> Result<crate::yt::WebAuth, String> {
    let cookies = read_youtube_cookies(app)?;
    let header = cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    let sapisid = cookies
        .iter()
        .find(|(name, _)| name == "SAPISID")
        .or_else(|| cookies.iter().find(|(name, _)| name == "__Secure-3PAPISID"))
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    Ok(crate::yt::WebAuth {
        cookie: header,
        sapisid,
    })
}

/// Closes the YouTube window and wipes the WebView2 profile data (cookies,
/// storage, cache), which signs the app out of YouTube and Google.
pub fn sign_out(app: &AppHandle) -> Result<WebSession, String> {
    if let Some(window) = app.get_webview_window(WEB_WINDOW) {
        let _ = window.close();
    }
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| "Главное окно не найдено".to_string())?;
    main.clear_all_browsing_data()
        .map_err(|e| format!("Не удалось очистить данные входа: {e}"))?;
    Ok(WebSession {
        signed_in: false,
        window_open: false,
    })
}
