//! YouTube access layer.
//!
//! Search and related videos come from YouTube's public InnerTube web endpoint,
//! the same API the youtube.com front-end uses. Video playback itself is done by
//! the official embedded IFrame player inside the webview, so nothing is
//! downloaded or bypassed here.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest as Sha1Digest, Sha1};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const DEFAULT_KEY: &str = "AIzaSyAO_FJ2SlqU8Q4STEHLGCilw_Y9_11qcW8";
const DEFAULT_CLIENT_VERSION: &str = "2.20261222.00.00";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const ACCEPT_LANGUAGE: &str = "ru-RU,ru;q=0.9,en;q=0.8";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Video {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub duration: String,
    #[serde(default)]
    pub thumbnail: String,
    #[serde(default)]
    pub views: String,
    #[serde(default)]
    pub published: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub channel_id: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SearchPage {
    pub items: Vec<Video>,
    pub continuation: Option<String>,
}

pub(crate) fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(25))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(USER_AGENT)
            .build()
            .expect("failed to build HTTP client")
    })
}

fn config_slot() -> &'static Mutex<Option<(String, String)>> {
    static SLOT: OnceLock<Mutex<Option<(String, String)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Returns `(innertube_api_key, client_version)`. The values are harvested from
/// the YouTube home page once per process and fall back to known-good defaults
/// when the page layout changes or the network is unavailable.
async fn api_config() -> (String, String) {
    if let Ok(guard) = config_slot().lock() {
        if let Some(cfg) = guard.as_ref() {
            return cfg.clone();
        }
    }
    match fetch_config().await {
        Ok(cfg) => {
            if let Ok(mut guard) = config_slot().lock() {
                *guard = Some(cfg.clone());
            }
            cfg
        }
        Err(_) => {
            (DEFAULT_KEY.to_string(), DEFAULT_CLIENT_VERSION.to_string())
        }
    }
}

async fn fetch_config() -> Result<(String, String), String> {
    let resp = client()
        .get("https://www.youtube.com/")
        .header("Accept-Language", ACCEPT_LANGUAGE)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text().await.map_err(|e| e.to_string())?;
    let key = extract_json_string(&text, "\"INNERTUBE_API_KEY\":\"")
        .unwrap_or_else(|| DEFAULT_KEY.to_string());
    let version = extract_json_string(&text, "\"INNERTUBE_CLIENT_VERSION\":\"")
        .unwrap_or_else(|| DEFAULT_CLIENT_VERSION.to_string());
    Ok((key, version))
}

fn extract_json_string(haystack: &str, needle: &str) -> Option<String> {
    let start = haystack.find(needle)? + needle.len();
    let rest = &haystack[start..];
    let end = rest.find('"')?;
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn context(client_version: &str) -> Value {
    json!({
        "client": {
            "clientName": "WEB",
            "clientVersion": client_version,
            "hl": "ru"
        }
    })
}

async fn api_post(endpoint: &str, body: Value) -> Result<Value, String> {
    let (key, _) = api_config().await;
    let url = format!("https://www.youtube.com/youtubei/v1/{endpoint}?key={key}&prettyPrint=false");
    let resp = client()
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Origin", "https://www.youtube.com")
        .header("Referer", "https://www.youtube.com/")
        .header("Accept-Language", ACCEPT_LANGUAGE)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Нет связи с YouTube: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("YouTube ответил ошибкой {}", status.as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("Некорректный ответ YouTube: {e}"))
}

/// Runs a YouTube search (or fetches the next page when `continuation` is set).
pub async fn search_page(query: &str, continuation: Option<&str>) -> Result<SearchPage, String> {
    let (_, version) = api_config().await;
    let body = match continuation {
        Some(token) => json!({ "context": context(&version), "continuation": token }),
        None => json!({ "context": context(&version), "query": query }),
    };
    let response = api_post("search", body).await?;
    Ok(parse_search(&response))
}

/// Fetches the "related videos" column for a video.
pub async fn related(video_id: &str) -> Result<Vec<Video>, String> {
    let (_, version) = api_config().await;
    let response = api_post(
        "next",
        json!({ "context": context(&version), "videoId": video_id }),
    )
    .await?;
    Ok(parse_next(&response, video_id))
}

/// Resolves basic metadata for a single video through YouTube's public oEmbed
/// endpoint. Used when the user opens a link pasted into the search box.
pub async fn video_meta(video_id: &str) -> Result<Video, String> {
    let url = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
    );
    let resp = client()
        .get(&url)
        .header("Accept-Language", ACCEPT_LANGUAGE)
        .send()
        .await
        .map_err(|e| format!("Нет связи с YouTube: {e}"))?;
    if !resp.status().is_success() {
        return Err("Видео недоступно или удалено".to_string());
    }
    let data: Value = resp
        .json()
        .await
        .map_err(|e| format!("Некорректный ответ YouTube: {e}"))?;
    let title = data
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if title.is_empty() {
        return Err("Видео недоступно или удалено".to_string());
    }
    let channel = data
        .get("author_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let thumbnail = data
        .get("thumbnail_url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| thumb(video_id));
    Ok(Video {
        id: video_id.to_string(),
        title,
        channel,
        thumbnail,
        ..Default::default()
    })
}

/// Extracts an 11-character video id from a URL, a raw id, or a share link.
pub fn parse_video_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_video_id(trimmed) {
        return Some(trimmed.to_string());
    }
    let lower = trimmed.to_lowercase();
    if !lower.contains("youtube.com") && !lower.contains("youtu.be") {
        return None;
    }
    for marker in ["watch?v=", "youtu.be/", "/shorts/", "/embed/", "/live/", "/v/"] {
        if let Some(pos) = trimmed.find(marker) {
            let rest = &trimmed[pos + marker.len()..];
            let id: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(11)
                .collect();
            if is_video_id(&id) {
                return Some(id);
            }
        }
    }
    None
}

fn is_video_id(s: &str) -> bool {
    s.len() == 11
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn thumb(video_id: &str) -> String {
    format!("https://i.ytimg.com/vi/{video_id}/mqdefault.jpg")
}

fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for part in path.split('.') {
        current = match part.parse::<usize>() {
            Ok(index) => current.get(index)?,
            Err(_) => current.get(part)?,
        };
    }
    Some(current)
}

/// Reads a "rich text" value: plain string, `simpleText`, `runs[].text` or `content`.
fn rich(value: &Value, path: &str) -> String {
    match at(value, path) {
        Some(node) => {
            if let Some(text) = node.as_str() {
                return text.to_string();
            }
            if let Some(text) = node.get("simpleText").and_then(|t| t.as_str()) {
                return text.to_string();
            }
            if let Some(content) = node.get("content").and_then(|t| t.as_str()) {
                return content.to_string();
            }
            if let Some(runs) = node.get("runs").and_then(|r| r.as_array()) {
                return runs
                    .iter()
                    .filter_map(|run| run.get("text").and_then(|t| t.as_str()))
                    .collect::<String>();
            }
            String::new()
        }
        None => String::new(),
    }
}

fn string_at(value: &Value, path: &str) -> String {
    at(value, path)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Finds a channel id (`UC...` browse id) anywhere inside a metadata subtree.
/// YouTube puts it in different places for the classic `videoRenderer` cards
/// and for the newer `lockupViewModel` cards.
fn channel_id_in(value: &Value) -> String {
    fn walk(v: &Value) -> Option<String> {
        match v {
            Value::Object(map) => {
                if let Some(browse) = map.get("browseEndpoint") {
                    if let Some(id) = browse.get("browseId").and_then(|x| x.as_str()) {
                        if id.starts_with("UC") && id.len() >= 24 {
                            return Some(id.to_string());
                        }
                    }
                }
                for child in map.values() {
                    if let Some(found) = walk(child) {
                        return Some(found);
                    }
                }
                None
            }
            Value::Array(items) => {
                for child in items {
                    if let Some(found) = walk(child) {
                        return Some(found);
                    }
                }
                None
            }
            _ => None,
        }
    }
    walk(value).unwrap_or_default()
}

fn thumb_from_list(value: &Value, path: &str) -> Option<String> {
    at(value, path)
        .and_then(|a| a.as_array())
        .and_then(|a| a.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(|s| s.to_string())
}

fn looks_like_duration(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    if t.contains(':') {
        return t.chars().all(|c| c.is_ascii_digit() || c == ':');
    }
    let lower = t.to_lowercase();
    matches!(
        lower.as_str(),
        "live" | "в эфире" | "прямой эфир" | "трансляция"
    )
}

fn collect_badge_text(value: &Value, out: &mut Option<String>) {
    if out.is_some() {
        return;
    }
    match value {
        Value::Object(map) => {
            if let Some(badge) = map.get("thumbnailBadgeViewModel") {
                if let Some(text) = badge.get("text").and_then(|t| t.as_str()) {
                    if looks_like_duration(text) {
                        *out = Some(text.to_string());
                        return;
                    }
                }
            }
            for (key, child) in map {
                if key == "animatedThumbnailOverlayViewModel" {
                    continue;
                }
                collect_badge_text(child, out);
                if out.is_some() {
                    return;
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_badge_text(child, out);
                if out.is_some() {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn parse_video_renderer(vr: &Value) -> Option<Video> {
    let id = vr.get("videoId")?.as_str()?.to_string();
    if !is_video_id(&id) {
        return None;
    }
    let title = rich(vr, "title");
    if title.is_empty() {
        return None;
    }
    let mut duration = rich(vr, "lengthText");
    if duration.is_empty() {
        duration = rich(vr, "thumbnailOverlays.0.thumbnailOverlayTimeStatusRenderer.text");
    }
    if duration.is_empty() {
        duration = rich(vr, "badges.0.metadataBadgeRenderer.label");
    }
    let thumbnail = thumb_from_list(vr, "thumbnail.thumbnails").unwrap_or_else(|| thumb(&id));
    Some(Video {
        id,
        title,
        channel: rich(vr, "ownerText"),
        channel_id: {
            let direct = string_at(vr, "ownerText.runs.0.navigationEndpoint.browseEndpoint.browseId");
            if direct.starts_with("UC") {
                direct
            } else {
                channel_id_in(vr.get("ownerText").unwrap_or(&Value::Null))
            }
        },
        duration,
        thumbnail,
        views: rich(vr, "viewCountText"),
        published: rich(vr, "publishedTimeText"),
        description: rich(vr, "detailedMetadataSnippets.0.snippetText"),
    })
}

fn parse_compact_video(vr: &Value) -> Option<Video> {
    let id = vr.get("videoId")?.as_str()?.to_string();
    if !is_video_id(&id) {
        return None;
    }
    let title = rich(vr, "title");
    if title.is_empty() {
        return None;
    }
    let thumbnail = thumb_from_list(vr, "thumbnail.thumbnails").unwrap_or_else(|| thumb(&id));
    let channel = {
        let short = rich(vr, "shortBylineText");
        if short.is_empty() {
            rich(vr, "longBylineText")
        } else {
            short
        }
    };
    Some(Video {
        id,
        title,
        channel,
        channel_id: {
            let direct = string_at(
                vr,
                "shortBylineText.runs.0.navigationEndpoint.browseEndpoint.browseId",
            );
            if direct.starts_with("UC") {
                direct
            } else {
                channel_id_in(vr.get("shortBylineText").unwrap_or(&Value::Null))
            }
        },
        duration: rich(vr, "lengthText"),
        thumbnail,
        views: rich(vr, "viewCountText"),
        published: rich(vr, "publishedTimeText"),
        description: rich(vr, "detailedMetadataSnippets.0.snippetText"),
    })
}

/// New-style search result card. Only plain videos are accepted: courses,
/// playlists, channels and mixes are skipped.
fn parse_lockup(lv: &Value) -> Option<Video> {
    if string_at(lv, "contentType") != "LOCKUP_CONTENT_TYPE_VIDEO" {
        return None;
    }
    let id = lv.get("contentId")?.as_str()?.to_string();
    if !is_video_id(&id) {
        return None;
    }
    let title = rich(lv, "metadata.lockupMetadataViewModel.title");
    if title.is_empty() {
        return None;
    }
    let mut channel = String::new();
    let mut views = String::new();
    let mut published = String::new();
    if let Some(rows) = at(
        lv,
        "metadata.lockupMetadataViewModel.metadata.contentMetadataViewModel.metadataRows",
    )
    .and_then(|r| r.as_array())
    {
        if let Some(parts) = rows
            .first()
            .and_then(|r| r.get("metadataParts"))
            .and_then(|p| p.as_array())
        {
            channel = string_at(parts.first()?, "text.content");
        }
        if let Some(parts) = rows
            .get(1)
            .and_then(|r| r.get("metadataParts"))
            .and_then(|p| p.as_array())
        {
            views = parts
                .first()
                .and_then(|p| at(p, "text.content"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            published = parts
                .get(1)
                .and_then(|p| at(p, "text.content"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
        }
    }
    let thumbnail = at(lv, "contentImage.thumbnailViewModel.image.sources")
        .and_then(|a| a.as_array())
        .and_then(|a| a.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .or_else(|| {
            at(
                lv,
                "contentImage.collectionThumbnailViewModel.primaryThumbnail.thumbnailViewModel.image.sources",
            )
            .and_then(|a| a.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
        })
        .map(|s| s.to_string())
        .unwrap_or_else(|| thumb(&id));
    let mut duration = None;
    if let Some(image) = at(lv, "contentImage") {
        collect_badge_text(image, &mut duration);
    }
    Some(Video {
        id,
        title,
        channel,
        channel_id: at(lv, "metadata")
            .map(channel_id_in)
            .unwrap_or_default(),
        duration: duration.unwrap_or_default(),
        thumbnail,
        views,
        published,
        description: String::new(),
    })
}

fn push_video(
    video: Video,
    out: &mut Vec<Video>,
    seen: &mut HashSet<String>,
    exclude: Option<&str>,
) {
    if Some(video.id.as_str()) == exclude {
        return;
    }
    if seen.insert(video.id.clone()) {
        out.push(video);
    }
}

fn collect_blocks(
    value: &Value,
    out: &mut Vec<Video>,
    continuation: &mut Option<String>,
    seen: &mut HashSet<String>,
    exclude: Option<&str>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                match key.as_str() {
                    "adSlotRenderer"
                    | "promotedVideoRenderer"
                    | "promotedSparklesWebRenderer"
                    | "promotedSparklesTextSearchRenderer"
                    | "carouselAdRenderer"
                    | "displayAdRenderer" => {}
                    "videoRenderer" => {
                        if let Some(video) = parse_video_renderer(child) {
                            push_video(video, out, seen, exclude);
                        }
                    }
                    "compactVideoRenderer" => {
                        if let Some(video) = parse_compact_video(child) {
                            push_video(video, out, seen, exclude);
                        }
                    }
                    "lockupViewModel" => {
                        if let Some(video) = parse_lockup(child) {
                            push_video(video, out, seen, exclude);
                        }
                    }
                    "gridVideoRenderer" => {
                        if let Some(video) = parse_video_renderer(child) {
                            push_video(video, out, seen, exclude);
                        }
                    }
                    "continuationCommand" => {
                        if continuation.is_none() {
                            if let Some(token) = child.get("token").and_then(|t| t.as_str()) {
                                if !token.is_empty() {
                                    *continuation = Some(token.to_string());
                                }
                            }
                        }
                    }
                    _ => collect_blocks(child, out, continuation, seen, exclude),
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_blocks(child, out, continuation, seen, exclude);
            }
        }
        _ => {}
    }
}

pub fn parse_search(response: &Value) -> SearchPage {
    let mut items = Vec::new();
    let mut continuation = None;
    let mut seen = HashSet::new();
    collect_blocks(response, &mut items, &mut continuation, &mut seen, None);
    SearchPage {
        items,
        continuation,
    }
}

pub fn parse_next(response: &Value, current_id: &str) -> Vec<Video> {
    let mut items = Vec::new();
    let mut continuation = None;
    let mut seen = HashSet::new();
    if let Some(results) = at(
        response,
        "contents.twoColumnWatchNextResults.secondaryResults.secondaryResults.results",
    ) {
        collect_blocks(
            results,
            &mut items,
            &mut continuation,
            &mut seen,
            Some(current_id),
        );
    }
    items.truncate(20);
    items
}

// ----------------------------------------------- authenticated web session

/// Cookies + SAPISID taken from the shared WebView2 profile (quick sign-in).
#[derive(Clone, Debug, Default)]
pub struct WebAuth {
    pub cookie: String,
    pub sapisid: String,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `Authorization: SAPISIDHASH <ts>_<sha1(ts + " " + SAPISID + " " + origin)>` —
/// the same header the youtube.com web client sends for signed-in requests.
pub fn sapisid_hash(sapisid: &str, origin: &str, timestamp: u64) -> String {
    let digest = Sha1::digest(format!("{timestamp} {sapisid} {origin}").as_bytes());
    format!("SAPISIDHASH {timestamp}_{}", hex(&digest))
}

fn web_context(client_version: &str) -> Value {
    json!({
        "client": { "clientName": "WEB", "clientVersion": client_version, "hl": "ru" },
        "user": { "lockedSafetyMode": false },
        "request": { "useSsl": true }
    })
}

async fn api_post_authed(endpoint: &str, body: Value, auth: &WebAuth) -> Result<Value, String> {
    let (key, _) = api_config().await;
    const ORIGIN: &str = "https://www.youtube.com";
    let url = format!("https://www.youtube.com/youtubei/v1/{endpoint}?key={key}&prettyPrint=false");
    let resp = client()
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Origin", ORIGIN)
        .header("Referer", "https://www.youtube.com/")
        .header("Accept-Language", ACCEPT_LANGUAGE)
        .header("X-Origin", ORIGIN)
        .header("X-Goog-AuthUser", "0")
        .header("Authorization", sapisid_hash(&auth.sapisid, ORIGIN, unix_now()))
        .header("Cookie", &auth.cookie)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Нет связи с YouTube: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("YouTube ответил ошибкой {}", status.as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("Некорректный ответ YouTube: {e}"))
}

fn signed_out_response(json: &Value) -> bool {
    let raw = json.to_string();
    raw.contains("signInEndpoint") || raw.contains("LOGIN_REQUIRED") || raw.contains("accountNotFound")
}

fn continuation_from_items(items: &[Value]) -> Option<String> {
    for item in items.iter().rev() {
        if let Some(token) = at(
            item,
            "continuationItemRenderer.continuationEndpoint.continuationCommand.token",
        )
        .and_then(|t| t.as_str())
        {
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn appended_continuation(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(action) = map.get("appendContinuationItemsAction") {
                if let Some(items) = action.get("continuationItems").and_then(|i| i.as_array()) {
                    if let Some(token) = continuation_from_items(items) {
                        return Some(token);
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = appended_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = appended_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn grid_continuation(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(grid) = map.get("richGridRenderer") {
                if let Some(items) = grid.get("contents").and_then(|c| c.as_array()) {
                    if let Some(token) = continuation_from_items(items) {
                        return Some(token);
                    }
                }
            }
            for (key, child) in map {
                if key == "richGridRenderer" {
                    continue;
                }
                if let Some(found) = grid_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = grid_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn any_continuation(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if key == "continuationCommand" {
                    if let Some(token) = child.get("token").and_then(|t| t.as_str()) {
                        if !token.is_empty() {
                            return Some(token.to_string());
                        }
                    }
                } else if let Some(found) = any_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = any_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// Finds the token of the next feed page: first in continuation responses
/// (`appendContinuationItemsAction`), then in the main rich grid of a browse
/// response, and only then anywhere else as a fallback.
fn extract_next_continuation(value: &Value) -> Option<String> {
    appended_continuation(value)
        .or_else(|| grid_continuation(value))
        .or_else(|| any_continuation(value))
}

/// Personalised feeds rendered by youtube.com for the signed-in web session:
/// `FEwhat_to_watch` (recommendations), `FEsubscriptions` (new videos of
/// subscribed channels), `FEhistory` (watch history), etc.
/// Pass the previous page's `continuation` token to load the next page.
pub async fn web_browse_videos(
    auth: &WebAuth,
    browse_id: &str,
    continuation: Option<&str>,
) -> Result<SearchPage, String> {
    if auth.cookie.is_empty() || auth.sapisid.is_empty() {
        return Err("Войдите в аккаунт YouTube: Настройки → Аккаунт YouTube → «Войти в аккаунт YouTube».".to_string());
    }
    let (_, version) = api_config().await;
    let body = match continuation {
        Some(token) => json!({ "context": web_context(&version), "continuation": token }),
        None => json!({ "context": web_context(&version), "browseId": browse_id }),
    };
    let json = api_post_authed("browse", body, auth).await?;
    let mut page = parse_search(&json);
    if page.items.is_empty() && signed_out_response(&json) {
        return Err("Сессия YouTube не активна. Войдите в аккаунт заново в настройках.".to_string());
    }
    page.continuation = extract_next_continuation(&json);
    Ok(page)
}

fn parse_channel_item(channel: &Value) -> Option<crate::google::Subscription> {
    let id = channel.get("channelId")?.as_str()?.to_string();
    if !id.starts_with("UC") {
        return None;
    }
    let title = rich(channel, "title");
    if title.is_empty() {
        return None;
    }
    let thumbnail = thumb_from_list(channel, "thumbnail.thumbnails").unwrap_or_default();
    let description = rich(channel, "descriptionSnippet");
    Some(crate::google::Subscription {
        channel_id: id,
        title,
        thumbnail,
        description,
    })
}

fn collect_channels(
    value: &Value,
    out: &mut Vec<crate::google::Subscription>,
    seen: &mut HashSet<String>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                match key.as_str() {
                    "channelRenderer" | "gridChannelRenderer" => {
                        if let Some(channel) = parse_channel_item(child) {
                            if seen.insert(channel.channel_id.clone()) {
                                out.push(channel);
                            }
                        }
                    }
                    _ => collect_channels(child, out, seen),
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_channels(child, out, seen);
            }
        }
        _ => {}
    }
}

/// Channels the signed-in user is subscribed to (`FEchannels`).
pub async fn web_browse_channels(
    auth: &WebAuth,
    browse_id: &str,
) -> Result<Vec<crate::google::Subscription>, String> {
    if auth.cookie.is_empty() || auth.sapisid.is_empty() {
        return Err("Войдите в аккаунт YouTube: Настройки → Аккаунт YouTube → «Войти в аккаунт YouTube».".to_string());
    }
    let (_, version) = api_config().await;
    let body = json!({ "context": web_context(&version), "browseId": browse_id });
    let json = api_post_authed("browse", body, auth).await?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    collect_channels(&json, &mut out, &mut seen);
    if out.is_empty() && signed_out_response(&json) {
        return Err("Сессия YouTube не активна. Войдите в аккаунт заново в настройках.".to_string());
    }
    Ok(out)
}

fn find_channel_metadata(value: &Value) -> (String, String) {
    fn walk(v: &Value) -> Option<(String, String)> {
        match v {
            Value::Object(map) => {
                if let Some(meta) = map.get("channelMetadataRenderer") {
                    let title = meta
                        .get("title")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string();
                    let thumbnail = meta
                        .get("avatar")
                        .and_then(|a| a.get("thumbnails"))
                        .and_then(|t| t.as_array())
                        .and_then(|t| t.last())
                        .and_then(|t| t.get("url"))
                        .and_then(|u| u.as_str())
                        .unwrap_or("")
                        .to_string();
                    if !title.is_empty() {
                        return Some((title, thumbnail));
                    }
                }
                for child in map.values() {
                    if let Some(found) = walk(child) {
                        return Some(found);
                    }
                }
                None
            }
            Value::Array(items) => {
                for child in items {
                    if let Some(found) = walk(child) {
                        return Some(found);
                    }
                }
                None
            }
            _ => None,
        }
    }
    walk(value).unwrap_or_default()
}

/// Latest uploads of a channel through the public web browse endpoint (works
/// without OAuth, so channel cards also open for the quick sign-in session).
pub async fn web_channel_videos(
    channel_id: &str,
) -> Result<crate::google::CollectionPage, String> {
    let valid = channel_id.starts_with("UC")
        && channel_id.len() == 24
        && channel_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err("Некорректный идентификатор канала".to_string());
    }
    let (_, version) = api_config().await;
    // "Videos" tab of a channel page (same params the web client uses).
    let body = json!({
        "context": context(&version),
        "browseId": channel_id,
        "params": "EgZ2aWRlb3PyBgQKAjoA"
    });
    let json = api_post("browse", body).await?;
    let page = parse_search(&json);
    let (title, thumbnail) = find_channel_metadata(&json);
    Ok(crate::google::CollectionPage {
        kind: "channel".to_string(),
        id: channel_id.to_string(),
        title: if title.is_empty() { "Канал".to_string() } else { title },
        subtitle: String::new(),
        thumbnail,
        videos: page.items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let raw = match name {
            "search" => include_str!("../tests/fixtures/search.json"),
            "search_more" => include_str!("../tests/fixtures/search_more.json"),
            "next" => include_str!("../tests/fixtures/next.json"),
            _ => panic!("unknown fixture"),
        };
        serde_json::from_str(raw).expect("fixture is valid JSON")
    }

    #[test]
    fn parses_first_search_page() {
        let page = parse_search(&fixture("search"));
        assert_eq!(page.items.len(), 17, "videos only; courses/shorts are skipped");
        assert!(page.continuation.is_some(), "pagination token expected");
        let first = &page.items[0];
        assert_eq!(first.id, "pzIRSleryNw");
        assert!(first.title.contains("RUST"));
        assert_eq!(first.channel, "ZARGO");
        assert_eq!(first.channel_id, "UCFRXBIq4hiz3jY6gbwfYhtQ");
        assert_eq!(first.duration, "2:57");
        assert!(first.views.contains("107"));
        assert!(first.thumbnail.starts_with("https://i.ytimg.com/"));
        assert!(!first.description.is_empty());
        // Every entry must be a valid 11-char video id, with no duplicates.
        let mut ids = HashSet::new();
        for item in &page.items {
            assert!(is_video_id(&item.id), "bad id: {}", item.id);
            assert!(ids.insert(item.id.clone()), "duplicate id: {}", item.id);
            assert!(!item.title.is_empty());
        }
        // Course/playlist lockups and the Shorts shelf must be excluded.
        assert!(page.items.iter().all(|v| !v.id.starts_with("PL")));
        assert!(page.items.iter().all(|v| v.id != "H6ML7P19ySw"));
    }

    #[test]
    fn parses_search_continuation_page() {
        let page = parse_search(&fixture("search_more"));
        assert!(page.items.len() >= 10, "got {}", page.items.len());
        assert!(page.items.iter().all(|v| is_video_id(&v.id)));
        let first = &page.items[0];
        assert!(!first.title.is_empty());
        assert!(!first.channel.is_empty());
    }

    #[test]
    fn parses_related_videos() {
        let items = parse_next(&fixture("next"), "dQw4w9WgXcQ");
        assert!(items.len() >= 10, "got {}", items.len());
        assert!(items.iter().all(|v| v.id != "dQw4w9WgXcQ"));
        assert!(items.iter().all(|v| is_video_id(&v.id)));
        assert!(items.iter().all(|v| !v.title.is_empty()));
        let first = &items[0];
        assert_eq!(first.id, "wHbdFDryNbY");
        assert_eq!(first.duration, "31:39");
        assert_eq!(first.channel, "Майкл Наки");
        assert_eq!(first.channel_id, "UCgpSieplNxXxLXYAzJLLpng");
        assert!(first.views.contains("696"));
        assert_eq!(first.published, "6 ч назад");
    }

    #[test]
    fn parses_video_ids_from_links() {
        assert_eq!(parse_video_id("dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(
            parse_video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42s").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            parse_video_id("https://youtu.be/dQw4w9WgXcQ?si=abc").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            parse_video_id("https://www.youtube.com/shorts/abcdefghijk").as_deref(),
            Some("abcdefghijk")
        );
        assert_eq!(
            parse_video_id("https://www.youtube.com/live/abcdefghijk").as_deref(),
            Some("abcdefghijk")
        );
        assert_eq!(parse_video_id("not a link"), None);
        assert_eq!(parse_video_id(""), None);
        assert_eq!(parse_video_id("https://example.com/watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn builds_sapisid_hash() {
        assert_eq!(
            sapisid_hash("SAPISID_VALUE", "https://www.youtube.com", 1_700_000_000),
            "SAPISIDHASH 1700000000_a9c98f59449b5946d5a6773e5448ba7015de77d3"
        );
    }

    #[test]
    fn parses_channels_from_channels_feed() {
        let json: Value = serde_json::from_str(
            r#"{"contents":{"gridRenderer":{"items":[
              {"gridChannelRenderer":{"channelId":"UC1234567890123456789012","title":{"simpleText":"Канал"},"thumbnail":{"thumbnails":[{"url":"https://yt3.ggpht.com/x"}]},"descriptionSnippet":{"runs":[{"text":"Описание"}]}}}
            ]}}}"#,
        )
        .unwrap();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        collect_channels(&json, &mut out, &mut seen);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].channel_id, "UC1234567890123456789012");
        assert_eq!(out[0].title, "Канал");
        assert_eq!(out[0].thumbnail, "https://yt3.ggpht.com/x");
        assert_eq!(out[0].description, "Описание");
    }

    #[test]
    fn skips_promoted_blocks_in_feeds() {
        let json: Value = serde_json::from_str(
            r#"{"richGridRenderer":{"contents":[
              {"richItemRenderer":{"content":{"videoRenderer":{"videoId":"aaaaaaaaaaa","title":{"runs":[{"text":"Обычное"}]},"ownerText":{"runs":[{"text":"К"}]}}}}},
              {"richItemRenderer":{"content":{"adSlotRenderer":{"fulfillmentContent":{"fulfilledLayout":{"videoRenderer":{"videoId":"bbbbbbbbbbb","title":{"runs":[{"text":"Реклама"}]},"ownerText":{"runs":[{"text":"К"}]}}}}}}}}
            ]}}"#,
        )
        .unwrap();
        let page = parse_search(&json);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "aaaaaaaaaaa");
        assert_eq!(page.items[0].channel_id, "");
    }

    #[test]
    fn extracts_feed_continuation_tokens() {
        let initial = json!({
            "contents": { "twoColumnBrowseResultsRenderer": { "tabs": [ { "tabRenderer": { "content": { "richGridRenderer": { "contents": [
                { "richItemRenderer": { "content": { "videoRenderer": { "videoId": "aaaaaaaaaaa", "title": { "runs": [ { "text": "A" } ] }, "ownerText": { "runs": [ { "text": "К" } ] } } } } },
                { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "FEED_NEXT" } } } }
            ] } } } } ] } } }
        );
        assert_eq!(extract_next_continuation(&initial).as_deref(), Some("FEED_NEXT"));
        let more = json!({
            "onResponseReceivedActions": [ { "appendContinuationItemsAction": { "continuationItems": [
                { "richItemRenderer": { "content": { "videoRenderer": { "videoId": "bbbbbbbbbbb", "title": { "runs": [ { "text": "B" } ] }, "ownerText": { "runs": [ { "text": "К" } ] } } } } },
                { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "FEED_NEXT_2" } } } }
            ] } } ] }
        );
        assert_eq!(extract_next_continuation(&more).as_deref(), Some("FEED_NEXT_2"));
        let page = parse_search(&more);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "bbbbbbbbbbb");
    }
}
