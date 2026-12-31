//! YouTube Data API v3 client for the signed-in Google account.
//!
//! Used for: account channel, subscriptions, subscription uploads feed,
//! channel uploads, the user's playlists and subscribe/unsubscribe.
//! The native "Watch Later" playlist is not available through the Data API
//! (YouTube rejects `WL` with `playlistOperationUnsupported`), so the local
//! "Смотреть позже" list stays in the app.

use crate::auth::{self, Account};
use crate::db::Db;
use crate::yt::Video;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const API_BASE: &str = "https://www.googleapis.com/youtube/v3";

#[derive(Debug, Clone, Serialize)]
pub struct Subscription {
    pub channel_id: String,
    pub title: String,
    pub thumbnail: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaylistInfo {
    pub id: String,
    pub title: String,
    pub thumbnail: String,
    pub item_count: i64,
    pub channel_title: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CollectionPage {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail: String,
    pub videos: Vec<Video>,
}

fn query(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", auth::encode(key), auth::encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn api_error(code: u16, json: &Value, raw: &str) -> String {
    let error = &json["error"];
    let message = error["message"].as_str().unwrap_or("");
    let reason = error["errors"]
        .get(0)
        .and_then(|e| e.get("reason"))
        .and_then(|r| r.as_str())
        .unwrap_or("");
    let friendly = match reason {
        "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded" => {
            "превышена квота YouTube API, попробуйте позже".to_string()
        }
        "insufficientPermissions" | "forbidden" | "authError" => {
            "недостаточно прав или доступ запрещён".to_string()
        }
        "subscriptionDuplicate" => "вы уже подписаны на этот канал".to_string(),
        "subscriptionForbidden" => "подписка на этот канал запрещена".to_string(),
        "channelNotFound" | "videoNotFound" | "playlistNotFound" => "ресурс не найден".to_string(),
        _ => String::new(),
    };
    if !friendly.is_empty() {
        format!("YouTube API ({code}): {friendly}")
    } else {
        let detail = if !message.is_empty() {
            message.to_string()
        } else if !reason.is_empty() {
            reason.to_string()
        } else {
            raw.chars().take(160).collect()
        };
        format!("YouTube API ({code}): {detail}")
    }
}

async fn request(
    db: &Db,
    method: reqwest::Method,
    url: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let mut force_refresh = false;
    loop {
        let token = auth::access_token(db, force_refresh).await?;
        let mut builder = crate::yt::client()
            .request(method.clone(), url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json");
        if let Some(payload) = &body {
            builder = builder.json(payload);
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| format!("Нет связи с YouTube API: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        let json: Value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        if status.is_success() {
            return Ok(json);
        }
        if status.as_u16() == 401 && !force_refresh {
            force_refresh = true;
            continue;
        }
        return Err(api_error(status.as_u16(), &json, &text));
    }
}

async fn api_get(db: &Db, path: &str, params: &[(&str, &str)]) -> Result<Value, String> {
    let url = format!("{API_BASE}/{path}?{}", query(params));
    request(db, reqwest::Method::GET, &url, None).await
}

fn best_thumb(thumbs: &Value) -> String {
    for key in ["high", "medium", "standard", "default", "maxres"] {
        if let Some(url) = thumbs
            .get(key)
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
        {
            return url.to_string();
        }
    }
    String::new()
}

/// Titles and descriptions from the API may contain HTML entities.
pub fn clean_text(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// "PT1H2M3S" -> "1:02:03", "PT12M3S" -> "12:03", "P0D" -> "" (live/unknown).
pub fn format_duration(iso: &str) -> String {
    if !iso.starts_with('P') {
        return String::new();
    }
    let mut total: u64 = 0;
    let mut number: u64 = 0;
    let mut in_time = false;
    for ch in iso.chars() {
        match ch {
            'P' => {}
            'T' => in_time = true,
            '0'..='9' => number = number * 10 + (ch as u64 - '0' as u64),
            'D' => {
                total += number * 86_400;
                number = 0;
            }
            'H' if in_time => {
                total += number * 3_600;
                number = 0;
            }
            'M' if in_time => {
                total += number * 60;
                number = 0;
            }
            'S' if in_time => {
                total += number;
                number = 0;
            }
            _ => number = 0,
        }
    }
    if total == 0 {
        return String::new();
    }
    let hours = total / 3_600;
    let minutes = (total % 3_600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub fn format_views(raw: &str) -> String {
    let Ok(n) = raw.parse::<u64>() else {
        return String::new();
    };
    let word = if (11..=14).contains(&(n % 100)) {
        "просмотров"
    } else {
        match n % 10 {
            1 => "просмотр",
            2..=4 => "просмотра",
            _ => "просмотров",
        }
    };
    format!("{} {word}", group_digits(n))
}

fn format_subscribers(raw: &str) -> String {
    let Ok(n) = raw.parse::<u64>() else {
        return String::new();
    };
    let word = if (11..=14).contains(&(n % 100)) {
        "подписчиков"
    } else {
        match n % 10 {
            1 => "подписчик",
            2..=4 => "подписчика",
            _ => "подписчиков",
        }
    };
    format!("{} {word}", group_digits(n))
}

/// "2026-12-31T06:00:00Z" -> "31.12.2026".
pub fn format_date(iso: &str) -> String {
    if iso.len() < 10 {
        return iso.to_string();
    }
    let date = &iso[..10];
    let mut parts = date.split('-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(y), Some(m), Some(d)) if y.len() == 4 && m.len() == 2 && d.len() == 2 => {
            format!("{d}.{m}.{y}")
        }
        _ => date.to_string(),
    }
}

fn string_field<'a>(value: &'a Value, path: &[&str]) -> &'a str {
    let mut current = value;
    for key in path {
        match current.get(key) {
            Some(next) => current = next,
            None => return "",
        }
    }
    current.as_str().unwrap_or("")
}

/// Fetches the channel of the signed-in account (used to confirm sign-in).
pub async fn fetch_account(db: &Db) -> Result<Account, String> {
    let json = api_get(db, "channels", &[("part", "snippet"), ("mine", "true")]).await?;
    let item = json
        .get("items")
        .and_then(|items| items.get(0))
        .ok_or_else(|| "У этого аккаунта Google нет канала YouTube".to_string())?;
    let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
    Ok(Account {
        channel_id: item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        title: clean_text(snippet.get("title").and_then(|v| v.as_str()).unwrap_or("")),
        thumbnail: best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null)),
    })
}

/// All channels the user is subscribed to (up to 400).
pub async fn subscriptions(db: &Db) -> Result<Vec<Subscription>, String> {
    let mut out = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..8 {
        let mut params: Vec<(&str, &str)> = vec![
            ("part", "snippet"),
            ("mine", "true"),
            ("maxResults", "50"),
            ("order", "alphabetical"),
        ];
        if let Some(token) = &page {
            params.push(("pageToken", token.as_str()));
        }
        let json = api_get(db, "subscriptions", &params).await?;
        for item in json
            .get("items")
            .and_then(|items| items.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
            let channel_id = string_field(&snippet, &["resourceId", "channelId"]).to_string();
            if channel_id.is_empty() {
                continue;
            }
            out.push(Subscription {
                channel_id,
                title: clean_text(string_field(&snippet, &["title"])),
                thumbnail: best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null)),
                description: clean_text(string_field(&snippet, &["description"])),
            });
        }
        page = json
            .get("nextPageToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if page.is_none() {
            break;
        }
    }
    Ok(out)
}

/// Recent uploads from the user's subscriptions (`activities` with home=true).
pub async fn feed(db: &Db) -> Result<Vec<Video>, String> {
    let json = api_get(
        db,
        "activities",
        &[
            ("part", "snippet,contentDetails"),
            ("mine", "true"),
            ("home", "true"),
            ("maxResults", "40"),
        ],
    )
    .await?;
    let mut videos: Vec<Video> = Vec::new();
    let mut seen = HashSet::new();
    for item in json
        .get("items")
        .and_then(|items| items.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
        if string_field(&snippet, &["type"]) != "upload" {
            continue;
        }
        let video_id = string_field(&item, &["contentDetails", "upload", "videoId"]).to_string();
        if video_id.is_empty() || !seen.insert(video_id.clone()) {
            continue;
        }
        videos.push(Video {
            id: video_id,
            title: clean_text(string_field(&snippet, &["title"])),
            channel: clean_text(string_field(&snippet, &["channelTitle"])),
            thumbnail: best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null)),
            published: format_date(string_field(&snippet, &["publishedAt"])),
            ..Default::default()
        });
    }
    enrich_videos(db, &mut videos).await;
    Ok(videos)
}

fn collect_details(json: &Value, out: &mut HashMap<String, Value>) {
    for item in json
        .get("items")
        .and_then(|items| items.as_array())
        .cloned()
        .unwrap_or_default()
    {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            out.insert(id.to_string(), item);
        }
    }
}

/// Adds duration/views/description/channelId to list items through `videos.list`.
async fn enrich_videos(db: &Db, videos: &mut [Video]) {
    let ids: Vec<String> = videos
        .iter()
        .filter(|v| !v.id.is_empty())
        .map(|v| v.id.clone())
        .collect();
    if ids.is_empty() {
        return;
    }
    let mut details: HashMap<String, Value> = HashMap::new();
    for chunk in ids.chunks(50) {
        let joined = chunk.join(",");
        if let Ok(json) = api_get(
            db,
            "videos",
            &[
                ("part", "snippet,contentDetails,statistics"),
                ("id", joined.as_str()),
                ("maxResults", "50"),
            ],
        )
        .await
        {
            collect_details(&json, &mut details);
        }
    }
    for video in videos.iter_mut() {
        let Some(item) = details.get(&video.id) else {
            continue;
        };
        let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
        if let Some(duration) = item
            .get("contentDetails")
            .and_then(|c| c.get("duration"))
            .and_then(|d| d.as_str())
        {
            video.duration = format_duration(duration);
        }
        if video.title.is_empty() {
            video.title = clean_text(string_field(&snippet, &["title"]));
        }
        if video.channel.is_empty() {
            video.channel = clean_text(string_field(&snippet, &["channelTitle"]));
        }
        if video.channel_id.is_empty() {
            video.channel_id = string_field(&snippet, &["channelId"]).to_string();
        }
        if video.thumbnail.is_empty() {
            video.thumbnail = best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null));
        }
        if video.published.is_empty() {
            video.published = format_date(string_field(&snippet, &["publishedAt"]));
        }
        if video.description.is_empty() {
            video.description = clean_text(string_field(&snippet, &["description"]));
        }
        if video.views.is_empty() {
            let count = item
                .get("statistics")
                .and_then(|s| s.get("viewCount"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            video.views = format_views(count);
        }
    }
}

async fn playlist_items_videos(
    db: &Db,
    playlist_id: &str,
    max_items: usize,
) -> Result<Vec<Video>, String> {
    let mut videos: Vec<Video> = Vec::new();
    let mut seen = HashSet::new();
    let mut page: Option<String> = None;
    while videos.len() < max_items {
        let mut params: Vec<(&str, &str)> = vec![
            ("part", "snippet,contentDetails"),
            ("playlistId", playlist_id),
            ("maxResults", "50"),
        ];
        if let Some(token) = &page {
            params.push(("pageToken", token.as_str()));
        }
        let json = api_get(db, "playlistItems", &params).await?;
        for item in json
            .get("items")
            .and_then(|items| items.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
            let video_id = {
                let from_details = string_field(&item, &["contentDetails", "videoId"]);
                if from_details.is_empty() {
                    string_field(&snippet, &["resourceId", "videoId"]).to_string()
                } else {
                    from_details.to_string()
                }
            };
            if video_id.is_empty() || !seen.insert(video_id.clone()) {
                continue;
            }
            let title = clean_text(string_field(&snippet, &["title"]));
            if title == "Deleted video" || title == "Private video" {
                continue;
            }
            let channel = {
                let owner = string_field(&snippet, &["videoOwnerChannelTitle"]);
                if owner.is_empty() {
                    clean_text(string_field(&snippet, &["channelTitle"]))
                } else {
                    clean_text(owner)
                }
            };
            let published = {
                let from_details = string_field(&item, &["contentDetails", "videoPublishedAt"]);
                if from_details.is_empty() {
                    string_field(&snippet, &["publishedAt"]).to_string()
                } else {
                    from_details.to_string()
                }
            };
            videos.push(Video {
                id: video_id,
                title,
                channel,
                channel_id: string_field(&snippet, &["videoOwnerChannelId"]).to_string(),
                thumbnail: best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null)),
                published: format_date(&published),
                ..Default::default()
            });
            if videos.len() >= max_items {
                break;
            }
        }
        page = json
            .get("nextPageToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if page.is_none() {
            break;
        }
    }
    enrich_videos(db, &mut videos).await;
    Ok(videos)
}

/// Latest uploads of a channel (public data, works with the user's token).
pub async fn channel_page(db: &Db, channel_id: &str) -> Result<CollectionPage, String> {
    if channel_id.is_empty() {
        return Err("Не указан канал".to_string());
    }
    let json = api_get(
        db,
        "channels",
        &[("part", "snippet,contentDetails,statistics"), ("id", channel_id)],
    )
    .await?;
    let item = json
        .get("items")
        .and_then(|items| items.get(0))
        .cloned()
        .ok_or_else(|| "Канал не найден".to_string())?;
    let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
    let title = {
        let raw = clean_text(string_field(&snippet, &["title"]));
        if raw.is_empty() {
            "Канал".to_string()
        } else {
            raw
        }
    };
    let thumbnail = best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null));
    let uploads = string_field(&item, &["contentDetails", "relatedPlaylists", "uploads"]).to_string();
    let subtitle = format_subscribers(string_field(&item, &["statistics", "subscriberCount"]));
    let mut page = CollectionPage {
        kind: "channel".to_string(),
        id: channel_id.to_string(),
        title,
        subtitle,
        thumbnail,
        videos: Vec::new(),
    };
    if !uploads.is_empty() {
        let mut videos = playlist_items_videos(db, &uploads, 30).await?;
        for video in &mut videos {
            if video.channel_id.is_empty() {
                video.channel_id = channel_id.to_string();
            }
            if video.channel.is_empty() {
                video.channel = page.title.clone();
            }
        }
        page.videos = videos;
    }
    Ok(page)
}

/// The signed-in user's own playlists.
pub async fn my_playlists(db: &Db) -> Result<Vec<PlaylistInfo>, String> {
    let mut out = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..4 {
        let mut params: Vec<(&str, &str)> = vec![
            ("part", "snippet,contentDetails"),
            ("mine", "true"),
            ("maxResults", "50"),
        ];
        if let Some(token) = &page {
            params.push(("pageToken", token.as_str()));
        }
        let json = api_get(db, "playlists", &params).await?;
        for item in json
            .get("items")
            .and_then(|items| items.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
            out.push(PlaylistInfo {
                id,
                title: clean_text(string_field(&snippet, &["title"])),
                thumbnail: best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null)),
                item_count: item
                    .get("contentDetails")
                    .and_then(|c| c.get("itemCount"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
                channel_title: clean_text(string_field(&snippet, &["channelTitle"])),
            });
        }
        page = json
            .get("nextPageToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if page.is_none() {
            break;
        }
    }
    Ok(out)
}

/// Videos of one playlist (up to 50).
pub async fn playlist_page(db: &Db, playlist_id: &str) -> Result<CollectionPage, String> {
    if playlist_id.is_empty() {
        return Err("Не указан плейлист".to_string());
    }
    let json = api_get(
        db,
        "playlists",
        &[("part", "snippet,contentDetails"), ("id", playlist_id)],
    )
    .await?;
    let item = json
        .get("items")
        .and_then(|items| items.get(0))
        .cloned()
        .unwrap_or(Value::Null);
    let snippet = item.get("snippet").cloned().unwrap_or(Value::Null);
    let title = {
        let raw = clean_text(string_field(&snippet, &["title"]));
        if raw.is_empty() {
            "Плейлист".to_string()
        } else {
            raw
        }
    };
    let videos = playlist_items_videos(db, playlist_id, 50).await?;
    let item_count = item
        .get("contentDetails")
        .and_then(|c| c.get("itemCount"))
        .and_then(|v| v.as_i64())
        .unwrap_or(videos.len() as i64);
    let subtitle = format!("{item_count} видео на YouTube");
    Ok(CollectionPage {
        kind: "playlist".to_string(),
        id: playlist_id.to_string(),
        title,
        subtitle,
        thumbnail: best_thumb(snippet.get("thumbnails").unwrap_or(&Value::Null)),
        videos,
    })
}

async fn find_subscription(db: &Db, channel_id: &str) -> Result<Option<String>, String> {
    let json = api_get(
        db,
        "subscriptions",
        &[
            ("part", "id"),
            ("mine", "true"),
            ("forChannelId", channel_id),
            ("maxResults", "5"),
        ],
    )
    .await?;
    Ok(json
        .get("items")
        .and_then(|items| items.as_array())
        .and_then(|items| items.first())
        .and_then(|item| item.get("id"))
        .and_then(|id| id.as_str())
        .map(|s| s.to_string()))
}

pub async fn is_subscribed(db: &Db, channel_id: &str) -> Result<bool, String> {
    if channel_id.is_empty() {
        return Ok(false);
    }
    Ok(find_subscription(db, channel_id).await?.is_some())
}

/// Subscribes to a channel or unsubscribes if already subscribed.
/// Returns the new subscription state.
pub async fn toggle_subscription(db: &Db, channel_id: &str) -> Result<bool, String> {
    if channel_id.is_empty() {
        return Err("Неизвестен канал этого видео".to_string());
    }
    if let Some(subscription_id) = find_subscription(db, channel_id).await? {
        let url = format!(
            "{API_BASE}/subscriptions?{}",
            query(&[("id", subscription_id.as_str())])
        );
        request(db, reqwest::Method::DELETE, &url, None).await?;
        Ok(false)
    } else {
        let url = format!("{API_BASE}/subscriptions?{}", query(&[("part", "snippet")]));
        let body = json!({
            "snippet": {
                "resourceId": { "kind": "youtube#channel", "channelId": channel_id }
            }
        });
        request(db, reqwest::Method::POST, &url, Some(body)).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_iso_durations() {
        assert_eq!(format_duration("PT1H2M3S"), "1:02:03");
        assert_eq!(format_duration("PT12M3S"), "12:03");
        assert_eq!(format_duration("PT45S"), "0:45");
        assert_eq!(format_duration("PT10H"), "10:00:00");
        assert_eq!(format_duration("P0D"), "");
        assert_eq!(format_duration(""), "");
    }

    #[test]
    fn formats_views_with_russian_plurals() {
        assert_eq!(format_views("1404045"), "1 404 045 просмотров");
        assert_eq!(format_views("1"), "1 просмотр");
        assert_eq!(format_views("22"), "22 просмотра");
        assert_eq!(format_views("11"), "11 просмотров");
        assert_eq!(format_views(""), "");
    }

    #[test]
    fn formats_dates_and_cleans_entities() {
        assert_eq!(format_date("2026-12-31T06:00:00Z"), "31.12.2026");
        assert_eq!(format_date("bad"), "bad");
        assert_eq!(clean_text("A &amp; B &#39;x&#39; &quot;y&quot;"), "A & B 'x' \"y\"");
    }
}
