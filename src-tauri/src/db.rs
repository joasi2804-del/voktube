//! SQLite persistence for the library: history with resume positions, watch
//! later, likes, the play queue, recent searches and settings.

use crate::yt::Video;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Db {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryItem {
    #[serde(flatten)]
    pub video: Video,
    pub watched_at: i64,
    pub position: f64,
    pub length: f64,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueItem {
    #[serde(rename = "row_id")]
    pub row_id: i64,
    #[serde(flatten)]
    pub video: Video,
    pub added_at: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct VideoState {
    pub watch_later: bool,
    pub liked: bool,
    pub position: f64,
    pub length: f64,
    pub finished: bool,
}

const VIDEO_COLS: &str =
    "v.id, v.title, v.channel, v.duration, v.thumbnail, v.views, v.published, v.description, v.channel_id";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn video_from_row(row: &Row<'_>) -> rusqlite::Result<Video> {
    Ok(Video {
        id: row.get(0)?,
        title: row.get(1)?,
        channel: row.get(2)?,
        duration: row.get(3)?,
        thumbnail: row.get(4)?,
        views: row.get(5)?,
        published: row.get(6)?,
        description: row.get(7)?,
        channel_id: row.get(8)?,
    })
}

fn upsert_video(conn: &Connection, video: &Video) -> rusqlite::Result<()> {
    // Partial metadata (for example from oEmbed) never overwrites richer data
    // that is already stored for the same video.
    conn.execute(
        "INSERT INTO videos (id, title, channel, duration, thumbnail, views, published, description, channel_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET
            title       = CASE WHEN excluded.title       <> '' THEN excluded.title       ELSE videos.title       END,
            channel     = CASE WHEN excluded.channel     <> '' THEN excluded.channel     ELSE videos.channel     END,
            duration    = CASE WHEN excluded.duration    <> '' THEN excluded.duration    ELSE videos.duration    END,
            thumbnail   = CASE WHEN excluded.thumbnail   <> '' THEN excluded.thumbnail   ELSE videos.thumbnail   END,
            views       = CASE WHEN excluded.views       <> '' THEN excluded.views       ELSE videos.views       END,
            published   = CASE WHEN excluded.published   <> '' THEN excluded.published   ELSE videos.published   END,
            description = CASE WHEN excluded.description <> '' THEN excluded.description ELSE videos.description END,
            channel_id  = CASE WHEN excluded.channel_id  <> '' THEN excluded.channel_id  ELSE videos.channel_id  END",
        params![
            video.id,
            video.title,
            video.channel,
            video.duration,
            video.thumbnail,
            video.views,
            video.published,
            video.description,
            video.channel_id
        ],
    )?;
    Ok(())
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path)
            .map_err(|e| format!("Не удалось открыть базу данных: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS videos (
                id          TEXT PRIMARY KEY,
                title       TEXT NOT NULL,
                channel     TEXT NOT NULL DEFAULT '',
                duration    TEXT NOT NULL DEFAULT '',
                thumbnail   TEXT NOT NULL DEFAULT '',
                views       TEXT NOT NULL DEFAULT '',
                published   TEXT NOT NULL DEFAULT '',
                description TEXT NOT NULL DEFAULT '',
                channel_id  TEXT NOT NULL DEFAULT ''
             );
             CREATE TABLE IF NOT EXISTS history (
                video_id  TEXT PRIMARY KEY REFERENCES videos(id) ON DELETE CASCADE,
                watched_at INTEGER NOT NULL,
                position  REAL NOT NULL DEFAULT 0,
                length    REAL NOT NULL DEFAULT 0,
                finished  INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS watch_later (
                video_id TEXT PRIMARY KEY REFERENCES videos(id) ON DELETE CASCADE,
                added_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS liked (
                video_id TEXT PRIMARY KEY REFERENCES videos(id) ON DELETE CASCADE,
                added_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS queue (
                id       INTEGER PRIMARY KEY AUTOINCREMENT,
                video_id TEXT NOT NULL REFERENCES videos(id) ON DELETE CASCADE,
                added_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS searches (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                query       TEXT NOT NULL UNIQUE,
                searched_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS auth (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("Не удалось подготовить базу данных: {e}"))?;
        // Migration for databases created before channel_id was stored.
        let has_channel_id: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('videos') WHERE name = 'channel_id'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if has_channel_id == 0 {
            let _ = conn.execute(
                "ALTER TABLE videos ADD COLUMN channel_id TEXT NOT NULL DEFAULT ''",
                [],
            );
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // ---------------------------------------------------------------- history

    pub fn history_touch(&self, video: &Video) -> Result<(), String> {
        let conn = self.lock();
        upsert_video(&conn, video).map_err(db_err)?;
        conn.execute(
            "INSERT INTO history (video_id, watched_at) VALUES (?1, ?2)
             ON CONFLICT(video_id) DO UPDATE SET watched_at = excluded.watched_at",
            params![video.id, now()],
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// Stores the playback position. A position at the very end marks the video
    /// as finished; starting it again clears the flag automatically.
    pub fn history_progress(&self, video_id: &str, position: f64, length: f64) -> Result<(), String> {
        let conn = self.lock();
        conn.execute(
            "UPDATE history SET position = ?2, length = ?3,
                finished = CASE
                    WHEN ?3 > 0 AND ?2 >= ?3 - 1.0 THEN 1
                    WHEN ?3 > 0 AND ?2 <  ?3 - 1.0 THEN 0
                    ELSE finished
                END
             WHERE video_id = ?1",
            params![video_id, position.max(0.0), length.max(0.0)],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn history_list(&self) -> Result<Vec<HistoryItem>, String> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {VIDEO_COLS}, h.watched_at, h.position, h.length, h.finished
             FROM history h JOIN videos v ON v.id = h.video_id
             ORDER BY h.watched_at DESC LIMIT 200"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(HistoryItem {
                    video: video_from_row(row)?,
                    watched_at: row.get(9)?,
                    position: row.get(10)?,
                    length: row.get(11)?,
                    finished: row.get::<_, i64>(12)? != 0,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn history_remove(&self, video_id: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM history WHERE video_id = ?1", params![video_id])
            .map_err(db_err)?;
        Ok(())
    }

    pub fn history_clear(&self) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM history", []).map_err(db_err)?;
        Ok(())
    }

    // ----------------------------------------------------------- watch later

    pub fn toggle_watch_later(&self, video: &Video) -> Result<bool, String> {
        let conn = self.lock();
        upsert_video(&conn, video).map_err(db_err)?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM watch_later WHERE video_id = ?1",
                params![video.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if exists.is_some() {
            conn.execute(
                "DELETE FROM watch_later WHERE video_id = ?1",
                params![video.id],
            )
            .map_err(db_err)?;
            Ok(false)
        } else {
            conn.execute(
                "INSERT INTO watch_later (video_id, added_at) VALUES (?1, ?2)",
                params![video.id, now()],
            )
            .map_err(db_err)?;
            Ok(true)
        }
    }

    pub fn watch_later_list(&self) -> Result<Vec<Video>, String> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {VIDEO_COLS} FROM watch_later w JOIN videos v ON v.id = w.video_id
             ORDER BY w.added_at DESC, v.id"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt.query_map([], |row| video_from_row(row)).map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    // ------------------------------------------------------------------ liked

    pub fn toggle_liked(&self, video: &Video) -> Result<bool, String> {
        let conn = self.lock();
        upsert_video(&conn, video).map_err(db_err)?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM liked WHERE video_id = ?1",
                params![video.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if exists.is_some() {
            conn.execute("DELETE FROM liked WHERE video_id = ?1", params![video.id])
                .map_err(db_err)?;
            Ok(false)
        } else {
            conn.execute(
                "INSERT INTO liked (video_id, added_at) VALUES (?1, ?2)",
                params![video.id, now()],
            )
            .map_err(db_err)?;
            Ok(true)
        }
    }

    pub fn liked_list(&self) -> Result<Vec<Video>, String> {
        let conn = self.lock();
        let sql = format!(
            "SELECT {VIDEO_COLS} FROM liked l JOIN videos v ON v.id = l.video_id
             ORDER BY l.added_at DESC, v.id"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt.query_map([], |row| video_from_row(row)).map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    // -------------------------------------------------------------- per-video

    pub fn video_state(&self, video_id: &str) -> Result<VideoState, String> {
        let conn = self.lock();
        let flag = |table: &str| -> Result<bool, String> {
            let sql = format!("SELECT 1 FROM {table} WHERE video_id = ?1");
            conn.query_row(&sql, params![video_id], |row| row.get::<_, i64>(0))
                .optional()
                .map(|v| v.is_some())
                .map_err(db_err)
        };
        let history: Option<(f64, f64, i64)> = conn
            .query_row(
                "SELECT position, length, finished FROM history WHERE video_id = ?1",
                params![video_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(db_err)?;
        Ok(VideoState {
            watch_later: flag("watch_later")?,
            liked: flag("liked")?,
            position: history.as_ref().map(|h| h.0).unwrap_or(0.0),
            length: history.as_ref().map(|h| h.1).unwrap_or(0.0),
            finished: history.as_ref().map(|h| h.2 != 0).unwrap_or(false),
        })
    }

    // ------------------------------------------------------------------ queue

    pub fn queue_list(&self) -> Result<Vec<QueueItem>, String> {
        let conn = self.lock();
        let sql = format!(
            "SELECT q.id, {VIDEO_COLS}, q.added_at
             FROM queue q JOIN videos v ON v.id = q.video_id ORDER BY q.id ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(QueueItem {
                    row_id: row.get(0)?,
                    video: video_from_row_offset(row, 1)?,
                    added_at: row.get(10)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn queue_add(&self, video: &Video) -> Result<Vec<QueueItem>, String> {
        {
            let conn = self.lock();
            upsert_video(&conn, video).map_err(db_err)?;
            conn.execute(
                "INSERT INTO queue (video_id, added_at) VALUES (?1, ?2)",
                params![video.id, now()],
            )
            .map_err(db_err)?;
        }
        self.queue_list()
    }

    pub fn queue_remove(&self, row_id: i64) -> Result<Vec<QueueItem>, String> {
        {
            let conn = self.lock();
            conn.execute("DELETE FROM queue WHERE id = ?1", params![row_id])
                .map_err(db_err)?;
        }
        self.queue_list()
    }

    pub fn queue_clear(&self) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM queue", []).map_err(db_err)?;
        Ok(())
    }

    // --------------------------------------------------------------- searches

    pub fn search_touch(&self, query: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO searches (query, searched_at) VALUES (?1, ?2)
             ON CONFLICT(query) DO UPDATE SET searched_at = excluded.searched_at",
            params![query, now()],
        )
        .map_err(db_err)?;
        conn.execute(
            "DELETE FROM searches WHERE id NOT IN
               (SELECT id FROM searches ORDER BY searched_at DESC, id DESC LIMIT 40)",
            [],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn searches_list(&self) -> Result<Vec<String>, String> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare("SELECT query FROM searches ORDER BY searched_at DESC, id DESC LIMIT 12")
            .map_err(db_err)?;
        let rows = stmt.query_map([], |row| row.get(0)).map_err(db_err)?;
        rows.collect::<Result<Vec<String>, _>>().map_err(db_err)
    }

    pub fn search_remove(&self, query: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM searches WHERE query = ?1", params![query])
            .map_err(db_err)?;
        Ok(())
    }

    pub fn searches_clear(&self) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM searches", []).map_err(db_err)?;
        Ok(())
    }

    // --------------------------------------------------------------- settings

    pub fn settings_all(&self) -> Result<HashMap<String, String>, String> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT key, value FROM settings").map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(db_err)?;
        let mut map = HashMap::new();
        for row in rows {
            let (key, value) = row.map_err(db_err)?;
            map.insert(key, value);
        }
        Ok(map)
    }

    pub fn setting_set(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(db_err)?;
        Ok(())
    }

    // ------------------------------------------------------------ auth (Google)

    pub fn auth_get(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.lock();
        conn.query_row("SELECT value FROM auth WHERE key = ?1", params![key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(db_err)
    }

    pub fn auth_set(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO auth (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn auth_delete(&self, key: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM auth WHERE key = ?1", params![key])
            .map_err(db_err)?;
        Ok(())
    }
}

fn video_from_row_offset(row: &Row<'_>, offset: usize) -> rusqlite::Result<Video> {
    Ok(Video {
        id: row.get(offset)?,
        title: row.get(offset + 1)?,
        channel: row.get(offset + 2)?,
        duration: row.get(offset + 3)?,
        thumbnail: row.get(offset + 4)?,
        views: row.get(offset + 5)?,
        published: row.get(offset + 6)?,
        description: row.get(offset + 7)?,
        channel_id: row.get(offset + 8)?,
    })
}

fn db_err(err: rusqlite::Error) -> String {
    format!("Ошибка базы данных: {err}")
}
