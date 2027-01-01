mod auth;
mod backdrop;
mod db;
mod google;
mod weblogin;
mod yt;

use db::{Db, HistoryItem, QueueItem, VideoState};
use std::collections::HashMap;
use std::path::PathBuf;
use tauri::{Emitter, Manager, State};
use yt::{SearchPage, Video};

/// Fallback data directory matching Tauri's app-data path for this identifier.
fn data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("com.rusttube.player")
    } else {
        PathBuf::from("rusttube-data")
    }
}

// ------------------------------------------------------------------ YouTube

#[tauri::command]
async fn search_videos(
    query: String,
    continuation: Option<String>,
    db: State<'_, Db>,
) -> Result<SearchPage, String> {
    let query = query.trim().to_string();
    if continuation.is_none() && query.is_empty() {
        return Ok(SearchPage::default());
    }
    let page = yt::search_page(&query, continuation.as_deref()).await?;
    if continuation.is_none() {
        let _ = db.search_touch(&query);
    }
    Ok(page)
}

#[tauri::command]
async fn fetch_related(video_id: String) -> Result<Vec<Video>, String> {
    if !yt::parse_video_id(&video_id).map(|id| id == video_id).unwrap_or(false) {
        return Err("Некорректный идентификатор видео".to_string());
    }
    yt::related(&video_id).await
}

#[tauri::command]
async fn fetch_video(id: String) -> Result<Video, String> {
    let video_id = yt::parse_video_id(&id).ok_or_else(|| "Не похоже на ссылку YouTube".to_string())?;
    yt::video_meta(&video_id).await
}

// ---------------------------------------------------------------- history

#[tauri::command]
fn history_list(db: State<'_, Db>) -> Result<Vec<HistoryItem>, String> {
    db.history_list()
}

#[tauri::command]
fn history_touch(video: Video, db: State<'_, Db>) -> Result<(), String> {
    db.history_touch(&video)
}

#[tauri::command]
fn history_progress(
    video_id: String,
    position: f64,
    length: f64,
    db: State<'_, Db>,
) -> Result<(), String> {
    db.history_progress(&video_id, position, length)
}

#[tauri::command]
fn history_remove(video_id: String, db: State<'_, Db>) -> Result<(), String> {
    db.history_remove(&video_id)
}

#[tauri::command]
fn history_clear(db: State<'_, Db>) -> Result<(), String> {
    db.history_clear()
}

// ------------------------------------------------------- watch later / liked

#[tauri::command]
fn toggle_watch_later(video: Video, db: State<'_, Db>) -> Result<bool, String> {
    db.toggle_watch_later(&video)
}

#[tauri::command]
fn watch_later_list(db: State<'_, Db>) -> Result<Vec<Video>, String> {
    db.watch_later_list()
}

#[tauri::command]
fn toggle_liked(video: Video, db: State<'_, Db>) -> Result<bool, String> {
    db.toggle_liked(&video)
}

#[tauri::command]
fn liked_list(db: State<'_, Db>) -> Result<Vec<Video>, String> {
    db.liked_list()
}

#[tauri::command]
fn video_state(video_id: String, db: State<'_, Db>) -> Result<VideoState, String> {
    db.video_state(&video_id)
}

// ------------------------------------------------------------------- queue

#[tauri::command]
fn queue_list(db: State<'_, Db>) -> Result<Vec<QueueItem>, String> {
    db.queue_list()
}

#[tauri::command]
fn queue_add(video: Video, db: State<'_, Db>) -> Result<Vec<QueueItem>, String> {
    db.queue_add(&video)
}

#[tauri::command]
fn queue_remove(row_id: i64, db: State<'_, Db>) -> Result<Vec<QueueItem>, String> {
    db.queue_remove(row_id)
}

#[tauri::command]
fn queue_clear(db: State<'_, Db>) -> Result<(), String> {
    db.queue_clear()
}

// ---------------------------------------------------------------- searches

#[tauri::command]
fn searches_list(db: State<'_, Db>) -> Result<Vec<String>, String> {
    db.searches_list()
}

#[tauri::command]
fn search_remove(query: String, db: State<'_, Db>) -> Result<(), String> {
    db.search_remove(&query)
}

#[tauri::command]
fn searches_clear(db: State<'_, Db>) -> Result<(), String> {
    db.searches_clear()
}

// ---------------------------------------------------------------- settings

#[tauri::command]
fn settings_get(db: State<'_, Db>) -> Result<HashMap<String, String>, String> {
    db.settings_all()
}

#[tauri::command]
fn setting_set(key: String, value: String, db: State<'_, Db>) -> Result<(), String> {
    db.setting_set(&key, &value)
}

// -------------------------------------------------------------------- misc

/// Opens a YouTube link in the system browser. Only YouTube URLs are accepted.
#[tauri::command]
fn open_external(url: String) -> Result<(), String> {
    let allowed = url.starts_with("https://www.youtube.com/")
        || url.starts_with("https://youtube.com/")
        || url.starts_with("https://m.youtube.com/")
        || url.starts_with("https://youtu.be/")
        || url.starts_with("https://console.cloud.google.com/");
    if !allowed {
        return Err("Разрешены только ссылки на YouTube".to_string());
    }

    #[cfg(windows)]
    {
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &url])
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    Ok(())
}

/// A YouTube URL (or video id) passed on the command line at launch.
#[tauri::command]
fn startup_video() -> Option<String> {
    std::env::args().skip(1).find_map(|arg| yt::parse_video_id(&arg))
}

#[tauri::command]
fn data_path(app: tauri::AppHandle) -> String {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("rusttube.db").to_string_lossy().to_string())
        .unwrap_or_else(|_| data_dir().join("rusttube.db").to_string_lossy().to_string())
}

// --------------------------------------------------------- Google account

#[tauri::command]
fn auth_status(db: State<'_, Db>) -> auth::AuthStatus {
    auth::status(&db)
}

#[tauri::command]
fn auth_set_client(
    client_id: String,
    client_secret: Option<String>,
    db: State<'_, Db>,
) -> Result<auth::AuthStatus, String> {
    auth::set_client(&db, &client_id, client_secret.as_deref())
}

#[tauri::command]
async fn auth_sign_in(db: State<'_, Db>) -> Result<auth::AuthStatus, String> {
    auth::sign_in(&db).await
}

#[tauri::command]
async fn auth_sign_out(db: State<'_, Db>) -> Result<auth::AuthStatus, String> {
    auth::sign_out(&db).await?;
    Ok(auth::status(&db))
}

#[tauri::command]
async fn yt_subscriptions(db: State<'_, Db>) -> Result<Vec<google::Subscription>, String> {
    google::subscriptions(&db).await
}

#[tauri::command]
async fn yt_feed(db: State<'_, Db>) -> Result<Vec<Video>, String> {
    google::feed(&db).await
}

#[tauri::command]
async fn yt_channel(channel_id: String, db: State<'_, Db>) -> Result<google::CollectionPage, String> {
    google::channel_page(&db, &channel_id).await
}

#[tauri::command]
async fn yt_playlists(db: State<'_, Db>) -> Result<Vec<google::PlaylistInfo>, String> {
    google::my_playlists(&db).await
}

#[tauri::command]
async fn yt_playlist(playlist_id: String, db: State<'_, Db>) -> Result<google::CollectionPage, String> {
    google::playlist_page(&db, &playlist_id).await
}

#[tauri::command]
async fn yt_is_subscribed(channel_id: String, db: State<'_, Db>) -> Result<bool, String> {
    google::is_subscribed(&db, &channel_id).await
}

#[tauri::command]
async fn yt_toggle_subscription(channel_id: String, db: State<'_, Db>) -> Result<bool, String> {
    google::toggle_subscription(&db, &channel_id).await
}

// ------------------------------------------- simple in-app YouTube sign-in

#[tauri::command]
async fn yt_web_open(app: tauri::AppHandle) -> Result<(), String> {
    weblogin::open(&app)
}

#[tauri::command]
async fn yt_web_session(app: tauri::AppHandle) -> Result<weblogin::WebSession, String> {
    weblogin::session(&app)
}

#[tauri::command]
async fn yt_web_sign_out(app: tauri::AppHandle) -> Result<weblogin::WebSession, String> {
    weblogin::sign_out(&app)
}

/// Re-applies the Acrylic tint for the active theme (dark or light).
#[tauri::command]
fn set_window_theme(app: tauri::AppHandle, theme: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    if let Some(window) = app.get_webview_window("main") {
        use tauri::window::{Color, Effect, EffectState, EffectsBuilder};
        let color = if theme == "light" {
            Color(240, 240, 238, 160)
        } else {
            Color(18, 18, 20, 150)
        };
        window
            .set_effects(
                EffectsBuilder::new()
                    .effect(Effect::Acrylic)
                    .state(EffectState::Active)
                    .radius(0.0)
                    .color(color)
                    .build(),
            )
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, theme);
    Ok(())
}

#[tauri::command]
async fn web_home_feed(
    app: tauri::AppHandle,
    continuation: Option<String>,
) -> Result<yt::SearchPage, String> {
    let auth = weblogin::youtube_auth(&app)?;
    yt::web_browse_videos(&auth, "FEwhat_to_watch", continuation.as_deref()).await
}

#[tauri::command]
async fn web_subscriptions_feed(
    app: tauri::AppHandle,
    continuation: Option<String>,
) -> Result<yt::SearchPage, String> {
    let auth = weblogin::youtube_auth(&app)?;
    yt::web_browse_videos(&auth, "FEsubscriptions", continuation.as_deref()).await
}

#[tauri::command]
async fn web_subscription_channels(
    app: tauri::AppHandle,
) -> Result<Vec<google::Subscription>, String> {
    let auth = weblogin::youtube_auth(&app)?;
    yt::web_browse_channels(&auth, "FEchannels").await
}

#[tauri::command]
async fn web_channel_videos(channel_id: String) -> Result<google::CollectionPage, String> {
    yt::web_channel_videos(&channel_id).await
}

/// WebView2 browser arguments configured for the main window.
///
/// Every other webview created at runtime (mini player, YouTube login window)
/// MUST use exactly the same arguments: WebView2 fails with
/// ERROR_INVALID_STATE (0x8007139F) when a second environment is created in the
/// same user-data folder with different options.
pub(crate) fn main_browser_args(app: &tauri::AppHandle) -> Option<String> {
    app.config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .and_then(|w| w.additional_browser_args.clone())
}

// ------------------------------------------------------------- mini player (PiP)

#[derive(Clone, serde::Serialize)]
struct MiniPlayerState {
    video_id: String,
    title: String,
    start: f64,
    rate: f64,
}

type MiniState = std::sync::Mutex<Option<MiniPlayerState>>;

/// Opens (or re-targets) the always-on-top mini player window.
#[tauri::command]
async fn mini_open(
    app: tauri::AppHandle,
    state: State<'_, MiniState>,
    video_id: String,
    title: String,
    start: f64,
    rate: f64,
) -> Result<(), String> {
    let payload = MiniPlayerState {
        video_id,
        title,
        start: start.max(0.0),
        rate: if rate > 0.0 { rate } else { 1.0 },
    };
    {
        let mut guard = state.lock().map_err(|_| "mini state poisoned".to_string())?;
        *guard = Some(payload.clone());
    }
    // Window already exists: re-use it (it may be hidden behind other windows).
    if let Some(win) = app.get_webview_window("mini") {
        let _ = win.show();
        let _ = win.set_focus();
        let _ = app.emit_to("mini", "mini-load", &payload);
        return Ok(());
    }
    // The mini webview must use exactly the same WebView2 browser arguments as
    // the main window: WebView2 refuses to create a second environment in the
    // same user-data folder with different options (ERROR_INVALID_STATE).
    let browser_args = main_browser_args(&app);
    let mut builder = tauri::WebviewWindowBuilder::new(
        &app,
        "mini",
        tauri::WebviewUrl::App("mini.html".into()),
    )
    .title("vokTube — мини-плеер")
    .inner_size(420.0, 236.0)
    .min_inner_size(280.0, 158.0)
    .decorations(false)
    .resizable(true)
    .always_on_top(true);
    if let Some(args) = browser_args {
        builder = builder.additional_browser_args(&args);
    }
    let win = builder.build().map_err(|e| e.to_string())?;
    // Start in the bottom-right corner of the primary monitor.
    if let Ok(Some(monitor)) = win.primary_monitor() {
        let scale = win.scale_factor().unwrap_or(1.0);
        let w = (420.0 * scale) as i32;
        let h = (236.0 * scale) as i32;
        let pos = monitor.position();
        let size = monitor.size();
        let x = pos.x + size.width as i32 - w - (42.0 * scale) as i32;
        let y = pos.y + size.height as i32 - h - (110.0 * scale) as i32;
        let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
    }
    let _ = win.set_focus();
    Ok(())
}

/// The mini window asks for the video it has to play (on load).
#[tauri::command]
fn mini_state(state: State<'_, MiniState>) -> Result<Option<MiniPlayerState>, String> {
    let guard = state.lock().map_err(|_| "mini state poisoned".to_string())?;
    Ok(guard.clone())
}

/// Closes the mini window and brings the main vokTube window back to the front.
/// The main window listens for `mini-closed` and resumes playback there.
#[tauri::command]
fn mini_close(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("mini") {
        let _ = win.close();
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(std::sync::Mutex::new(None::<MiniPlayerState>))
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                let app = window.app_handle().clone();
                match window.label() {
                    "mini" => {
                        // playback is handed back to the main window
                        let _ = app.emit_to("main", "mini-closed", ());
                    }
                    "main" => {
                        // closing the app also closes the mini player
                        if let Some(mini) = app.get_webview_window("mini") {
                            let _ = mini.close();
                        }
                    }
                    _ => {}
                }
            }
        })
        .setup(|app| {
            let dir = app.path().app_data_dir().unwrap_or_else(|_| data_dir());
            std::fs::create_dir_all(&dir).map_err(|e| format!("Папка данных недоступна: {e}"))?;
            let db = Db::open(&dir.join("rusttube.db"))?;
            app.manage(db);
            // Real see-through background: legacy accent-policy acrylic with
            // a dark tint (DWM Acrylic on Windows 11 ignores the tint colour).
            if let Some(window) = app.get_webview_window("main") {
                let _ = backdrop::apply_acrylic_tint(&window, 8, 8, 10, 200);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            search_videos,
            fetch_related,
            fetch_video,
            history_list,
            history_touch,
            history_progress,
            history_remove,
            history_clear,
            toggle_watch_later,
            watch_later_list,
            toggle_liked,
            liked_list,
            video_state,
            queue_list,
            queue_add,
            queue_remove,
            queue_clear,
            searches_list,
            search_remove,
            searches_clear,
            settings_get,
            setting_set,
            open_external,
            startup_video,
            data_path,
            auth_status,
            auth_set_client,
            auth_sign_in,
            auth_sign_out,
            yt_subscriptions,
            yt_feed,
            yt_channel,
            yt_playlists,
            yt_playlist,
            yt_is_subscribed,
            yt_toggle_subscription,
            yt_web_open,
            yt_web_session,
            yt_web_sign_out,
            set_window_theme,
            web_home_feed,
            web_subscriptions_feed,
            web_subscription_channels,
            web_channel_videos,
            mini_open,
            mini_state,
            mini_close
        ])
        .run(tauri::generate_context!())
        .expect("error while running vokTube");
}
