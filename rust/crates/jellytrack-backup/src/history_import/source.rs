//! Reads the playback history exported by other tools.
//!
//! The two sources date a playback differently: Playback Reporting stores when it
//! started, in the server's local time, while Jellystat stores when it ended.

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use jellytrack_db::parse_time;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::error::{BackupError, BackupResult};

const SQLITE_HEADER: &[u8] = b"SQLite format 3\0";
const PLUGIN_COLUMNS: usize = 9;
/// A longer playback is a session its tool never closed.
const MAX_SECONDS: i64 = 24 * 3600;
const LOCAL_LAYOUTS: &[&str] = &["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"];

/// Tool that wrote an imported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HistorySource {
    /// Jellyfin's Playback Reporting plugin: its database or its TSV backup.
    PlaybackReporting,
    /// A Jellystat backup.
    Jellystat,
}

/// One playback, before its account and title are looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SourcePlay {
    pub user: String,
    pub item: String,
    pub item_type: Option<String>,
    pub title: Option<String>,
    pub parent: Option<String>,
    pub method: &'static str,
    pub client: Option<String>,
    pub device: Option<String>,
    pub started: DateTime<Utc>,
    pub seconds: i64,
}

#[derive(Debug)]
pub(super) struct SourceHistory {
    pub source: HistorySource,
    pub plays: Vec<SourcePlay>,
    /// Rows without an account, a title, a readable date or a plausible duration.
    pub invalid: usize,
}

impl SourceHistory {
    fn collect(source: HistorySource, rows: impl Iterator<Item = Option<SourcePlay>>) -> Self {
        let mut history = Self {
            source,
            plays: Vec::new(),
            invalid: 0,
        };
        for row in rows {
            match row {
                Some(play) => history.plays.push(play),
                None => history.invalid += 1,
            }
        }
        history
    }
}

/// Recognizes the file by its content and reads every playback it holds. Dates without
/// an offset are read in `tz`.
pub(super) async fn read_history<Tz>(data: Vec<u8>, tz: Tz) -> BackupResult<SourceHistory>
where
    Tz: TimeZone + Send + 'static,
{
    if data.starts_with(SQLITE_HEADER) {
        return read_plugin_database(data, &tz).await;
    }
    // Parsing a large backup would hold up every other request.
    tokio::task::spawn_blocking(move || read_text(&data, &tz))
        .await
        .map_err(|err| BackupError::InvalidFormat(format!("history import interrupted: {err}")))?
}

fn read_text<Tz: TimeZone>(data: &[u8], tz: &Tz) -> BackupResult<SourceHistory> {
    let text = std::str::from_utf8(data).map_err(|_| unsupported())?;
    let text = text.trim_start_matches('\u{feff}');
    match text.trim_start().as_bytes().first() {
        Some(b'[') => {
            let mut tables = JellystatTables::default();
            for part in serde_json::from_str::<Vec<JellystatTables>>(text)? {
                tables.append(part);
            }
            Ok(tables.into_history(tz))
        }
        Some(b'{') => Ok(read_jellystat_lines(text)?.into_history(tz)),
        _ => read_plugin_tsv(text, tz),
    }
}

fn unsupported() -> BackupError {
    BackupError::InvalidFormat("unsupported history file".to_owned())
}

// ── Playback Reporting ──

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct PluginRow {
    date_created: Value,
    user_id: Value,
    item_id: Value,
    item_type: Value,
    item_name: Value,
    playback_method: Value,
    client_name: Value,
    device_name: Value,
    play_duration: Value,
}

impl PluginRow {
    fn into_play<Tz: TimeZone>(self, tz: &Tz) -> Option<SourcePlay> {
        Some(SourcePlay {
            user: text(&self.user_id)?,
            item: text(&self.item_id)?,
            item_type: text(&self.item_type),
            title: text(&self.item_name),
            parent: None,
            method: play_method(&self.playback_method),
            client: text(&self.client_name),
            device: text(&self.device_name),
            started: instant(&text(&self.date_created)?, tz)?,
            seconds: seconds(&self.play_duration)?,
        })
    }
}

fn read_plugin_tsv<Tz: TimeZone>(text: &str, tz: &Tz) -> BackupResult<SourceHistory> {
    let rows = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            if columns.len() != PLUGIN_COLUMNS {
                return None;
            }
            let value = |index: usize| Value::from(columns[index]);
            PluginRow {
                date_created: value(0),
                user_id: value(1),
                item_id: value(2),
                item_type: value(3),
                item_name: value(4),
                playback_method: value(5),
                client_name: value(6),
                device_name: value(7),
                play_duration: value(8),
            }
            .into_play(tz)
        });
    let history = SourceHistory::collect(HistorySource::PlaybackReporting, rows);
    // Any text file reaches this point: without one readable line it is something else.
    if history.plays.is_empty() {
        return Err(unsupported());
    }
    Ok(history)
}

async fn read_plugin_database<Tz: TimeZone>(data: Vec<u8>, tz: &Tz) -> BackupResult<SourceHistory> {
    type Row = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
    );
    let file = tempfile::NamedTempFile::new()
        .map_err(|err| BackupError::io("create temporary history file", err))?;
    tokio::fs::write(file.path(), data)
        .await
        .map_err(|err| BackupError::io("write temporary history file", err))?;

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(file.path())
                .read_only(true)
                .immutable(true),
        )
        .await
        .map_err(|_| unsupported())?;
    let rows: Result<Vec<Row>, sqlx::Error> = sqlx::query_as(
        r#"SELECT CAST("DateCreated" AS TEXT),CAST("UserId" AS TEXT),CAST("ItemId" AS TEXT),CAST("ItemType" AS TEXT),CAST("ItemName" AS TEXT),CAST("PlaybackMethod" AS TEXT),CAST("ClientName" AS TEXT),CAST("DeviceName" AS TEXT),CAST("PlayDuration" AS INTEGER) FROM "PlaybackActivity""#,
    )
    .fetch_all(&pool)
    .await;
    // The file can only be deleted once it is closed.
    pool.close().await;
    let rows = rows.map_err(|_| unsupported())?;

    Ok(SourceHistory::collect(
        HistorySource::PlaybackReporting,
        rows.into_iter().map(|row| {
            PluginRow {
                date_created: row.0.into(),
                user_id: row.1.into(),
                item_id: row.2.into(),
                item_type: row.3.into(),
                item_name: row.4.into(),
                playback_method: row.5.into(),
                client_name: row.6.into(),
                device_name: row.7.into(),
                play_duration: row.8.into(),
            }
            .into_play(tz)
        }),
    ))
}

// ── Jellystat ──

/// The tables this import reads; a backup also holds the whole library.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct JellystatTables {
    #[serde(rename = "jf_playback_activity")]
    activity: Vec<JellystatActivity>,
    #[serde(rename = "jf_playback_reporting_plugin_data")]
    plugin_rows: Vec<PluginRow>,
    #[serde(rename = "jf_library_items")]
    items: Vec<JellystatItem>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct JellystatActivity {
    user_id: Value,
    /// The series, for an episode.
    now_playing_item_id: Value,
    now_playing_item_name: Value,
    episode_id: Value,
    season_id: Value,
    playback_duration: Value,
    play_method: Value,
    client: Value,
    device_name: Value,
    activity_date_inserted: Value,
    /// Copied by Jellystat from Playback Reporting, with the start as its date.
    #[serde(rename = "imported")]
    imported: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct JellystatItem {
    id: Value,
    r#type: Value,
}

#[derive(Deserialize)]
struct JellystatLine {
    #[serde(rename = "type")]
    kind: String,
    table: String,
}

#[derive(Deserialize)]
struct JellystatRow<T> {
    data: T,
}

impl JellystatTables {
    fn append(&mut self, mut other: Self) {
        self.activity.append(&mut other.activity);
        self.plugin_rows.append(&mut other.plugin_rows);
        self.items.append(&mut other.items);
    }

    fn into_history<Tz: TimeZone>(self, tz: &Tz) -> SourceHistory {
        let types: std::collections::HashMap<String, String> = self
            .items
            .iter()
            .filter_map(|item| Some((text(&item.id)?, text(&item.r#type)?)))
            .collect();
        let activity = self
            .activity
            .into_iter()
            .map(|row| row.into_play(tz, &types));
        let copied = self.plugin_rows.into_iter().map(|row| row.into_play(tz));
        SourceHistory::collect(HistorySource::Jellystat, activity.chain(copied))
    }
}

impl JellystatActivity {
    fn into_play<Tz: TimeZone>(
        self,
        tz: &Tz,
        types: &std::collections::HashMap<String, String>,
    ) -> Option<SourcePlay> {
        let seconds = seconds(&self.playback_duration)?;
        let date = instant(&text(&self.activity_date_inserted)?, tz)?;
        let started = if self.imported == Value::Bool(true) {
            date
        } else {
            date - Duration::seconds(seconds)
        };
        let listed = text(&self.now_playing_item_id);
        let episode = text(&self.episode_id);
        let item_type = if episode.is_some() {
            Some("Episode".to_owned())
        } else {
            listed.as_ref().and_then(|id| types.get(id).cloned())
        };
        Some(SourcePlay {
            user: text(&self.user_id)?,
            item: episode.or(listed)?,
            item_type,
            title: text(&self.now_playing_item_name),
            parent: text(&self.season_id),
            method: play_method(&self.play_method),
            client: text(&self.client),
            device: text(&self.device_name),
            started,
            seconds,
        })
    }
}

/// Current Jellystat versions write one JSON object per line.
fn read_jellystat_lines(text: &str) -> BackupResult<JellystatTables> {
    let mut tables = JellystatTables::default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let header: JellystatLine = serde_json::from_str(line)?;
        if header.kind != "row" {
            continue;
        }
        match header.table.as_str() {
            "jf_playback_activity" => tables
                .activity
                .push(serde_json::from_str::<JellystatRow<_>>(line)?.data),
            "jf_playback_reporting_plugin_data" => tables
                .plugin_rows
                .push(serde_json::from_str::<JellystatRow<_>>(line)?.data),
            "jf_library_items" => tables
                .items
                .push(serde_json::from_str::<JellystatRow<_>>(line)?.data),
            _ => {}
        }
    }
    Ok(tables)
}

// ── Values ──

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(500).collect())
}

/// PostgreSQL's `BIGINT` reaches a Jellystat backup as text.
fn seconds(value: &Value) -> Option<i64> {
    let seconds = value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())?;
    (1..=MAX_SECONDS).contains(&seconds).then_some(seconds)
}

fn play_method(value: &Value) -> &'static str {
    let method = value.as_str().unwrap_or_default().to_ascii_lowercase();
    // Playback Reporting adds the codecs: `Transcode (v:direct a:aac)`.
    if method.starts_with("transcod") {
        "Transcode"
    } else if method.starts_with("directstream") || method.starts_with("remux") {
        "DirectStream"
    } else if method.starts_with("directplay") {
        "DirectPlay"
    } else {
        "Unknown"
    }
}

/// Reads a date, in `tz` unless it carries its own offset.
fn instant<Tz: TimeZone>(raw: &str, tz: &Tz) -> Option<DateTime<Utc>> {
    let local = LOCAL_LAYOUTS
        .iter()
        .find_map(|layout| NaiveDateTime::parse_from_str(raw, layout).ok());
    let Some(local) = local else {
        return parse_time(raw).ok();
    };
    // The hour skipped by daylight saving time never existed: read the next one.
    [local, local + Duration::hours(1)]
        .iter()
        .find_map(|time| tz.from_local_datetime(time).earliest())
        .map(|time| time.with_timezone(&Utc))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use chrono::FixedOffset;

    use super::*;

    fn at(raw: &str) -> DateTime<Utc> {
        parse_time(raw).unwrap()
    }

    #[test]
    fn dates_without_an_offset_are_local() {
        let paris = FixedOffset::east_opt(3600).unwrap();
        assert_eq!(
            instant("2026-01-02 20:00:00.1234567", &paris).unwrap(),
            at("2026-01-02T19:00:00.1234567Z")
        );
        assert_eq!(
            instant("2026-01-02T20:00:00.000Z", &paris).unwrap(),
            at("2026-01-02T20:00:00Z")
        );
        assert_eq!(instant("yesterday", &paris), None);
    }

    #[test]
    fn methods_lose_their_codecs() {
        for (raw, expected) in [
            ("Transcode (v:direct a:aac)", "Transcode"),
            ("DirectStream", "DirectStream"),
            ("DirectPlay", "DirectPlay"),
            ("", "Unknown"),
        ] {
            assert_eq!(play_method(&Value::from(raw)), expected);
        }
    }

    #[test]
    fn unclosed_sessions_and_empty_ones_are_refused() {
        assert_eq!(seconds(&Value::from("90")), Some(90));
        assert_eq!(seconds(&Value::from(0)), None);
        assert_eq!(seconds(&Value::from(MAX_SECONDS + 1)), None);
    }
}
