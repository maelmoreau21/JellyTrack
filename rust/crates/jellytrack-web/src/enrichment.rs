//! Playback row enrichment shared by history, profile, and live-stream routes:
//! telemetry timelines, reconnection tagging, audio bitrate extraction, and
//! batched parent/grandparent media subtitles.
//!
//! Mirrors Go's `enrichHistory` and `profileMediaSubtitle`.

use std::collections::{HashMap, HashSet};

use jellytrack_db::{Database, api_time, parse_time};
use serde_json::{Map, Value, json};

use crate::library_access::SqlFilterClause;

type TelemetryRow = (String, String, i64, String, Option<String>);
type ParentMeta = (String, String, String); // (title, parentId, artist)
type MediaKey = (String, String); // (serverId, jellyfinMediaId)

const ENRICH_BATCH: usize = 500;

/// Marks `isReconnection = true` on items where another session for the same
/// `(userId, serverId, mediaId)` ended within 30 seconds of `startedAt`.
pub fn mark_profile_reconnections(items: &mut [Map<String, Value>]) {
    let mut ends: HashMap<(String, String, String), Vec<(String, i64)>> = HashMap::new();

    for item in items.iter_mut() {
        item.insert("isReconnection".to_owned(), Value::Bool(false));
        if let Some(ended) = item.get("endedAt").and_then(Value::as_str)
            && let Ok(dt) = parse_time(ended)
        {
            let ms = dt.timestamp_millis();
            if ms > 0 {
                let key = (
                    map_str(item, "userId").to_owned(),
                    map_str(item, "serverId").to_owned(),
                    map_str(item, "mediaId").to_owned(),
                );
                ends.entry(key)
                    .or_default()
                    .push((map_str(item, "id").to_owned(), ms));
            }
        }
    }

    for list in ends.values_mut() {
        list.sort_by_key(|(_, ms)| *ms);
    }

    for item in items.iter_mut() {
        let Some(started) = item.get("startedAt").and_then(Value::as_str) else {
            continue;
        };
        let Ok(dt) = parse_time(started) else {
            continue;
        };
        let at = dt.timestamp_millis();
        if at <= 0 {
            continue;
        }
        let item_id = map_str(item, "id");
        let key = (
            map_str(item, "userId").to_owned(),
            map_str(item, "serverId").to_owned(),
            map_str(item, "mediaId").to_owned(),
        );
        let Some(candidates) = ends.get(&key) else {
            continue;
        };
        let start = candidates.partition_point(|(_, ms)| *ms < at - 30_000);
        for (cand_id, cand_ms) in &candidates[start..] {
            if *cand_ms > at + 30_000 {
                break;
            }
            if cand_id != item_id {
                item.insert("isReconnection".to_owned(), Value::Bool(true));
                break;
            }
        }
    }
}

/// Enriches history items (in batches of 500) with up to 200 latest telemetry
/// events per playback, resolved `audioBitrateKbps`, `versionName`, and `mediaSubtitle`.
pub async fn enrich_history(
    db: &Database,
    access: &SqlFilterClause,
    items: &mut [Map<String, Value>],
) -> Result<(), sqlx::Error> {
    for chunk in items.chunks_mut(ENRICH_BATCH) {
        enrich_history_batch(db, access, chunk).await?;
    }
    Ok(())
}

/// Sets only `audioBitrateKbps`, the one telemetry value of the log export, so
/// exporting the whole history never keeps every timeline in memory.
pub async fn enrich_audio_bitrates(
    db: &Database,
    items: &mut [Map<String, Value>],
) -> Result<(), sqlx::Error> {
    for chunk in items.chunks_mut(ENRICH_BATCH) {
        let mut rates: HashMap<String, f64> = HashMap::new();
        // Most recent event first: the first recorded rate wins.
        for (id, _, _, _, raw_meta) in fetch_telemetry_batch(db, &item_ids(chunk)).await? {
            if !rates.contains_key(&id)
                && let Some(raw) = raw_meta
                && let Ok(fields) = serde_json::from_str::<Map<String, Value>>(&raw)
                && let Some(rate) = recorded_history_audio_bitrate(&fields)
            {
                rates.insert(id, rate);
            }
        }
        for item in chunk {
            let rate = rates
                .get(map_str(item, "id"))
                .copied()
                .or_else(|| audio_only_bitrate(item));
            item.insert("audioBitrateKbps".to_owned(), json!(rate));
        }
    }
    Ok(())
}

fn item_ids(items: &[Map<String, Value>]) -> Vec<String> {
    items
        .iter()
        .map(|item| map_str(item, "id").to_owned())
        .collect()
}

/// The total bitrate of a media that only carries audio is its audio bitrate.
fn audio_only_bitrate(item: &Map<String, Value>) -> Option<f64> {
    if !matches!(
        map_str(item, "type"),
        "Audio" | "Track" | "MusicTrack" | "MusicAlbum" | "AudioBook"
    ) {
        return None;
    }
    item.get("bitrate")
        .and_then(Value::as_f64)
        .filter(|rate| *rate > 0.0)
}

async fn enrich_history_batch(
    db: &Database,
    access: &SqlFilterClause,
    items: &mut [Map<String, Value>],
) -> Result<(), sqlx::Error> {
    let ids = item_ids(items);
    let (telemetry, lineage) = tokio::join!(
        fetch_telemetry_batch(db, &ids),
        MediaLineage::load(
            db,
            access,
            items.iter().map(|item| MediaRef {
                server_id: map_str(item, "serverId"),
                kind: map_str(item, "type"),
                parent_id: map_str(item, "parentId"),
            }),
        ),
    );
    let telemetry = telemetry?;

    for item in items.iter_mut() {
        item.insert("telemetryEvents".to_owned(), Value::Array(Vec::new()));
        item.insert("audioBitrateKbps".to_owned(), Value::Null);
    }
    let idx_by_id: HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx))
        .collect();
    for (id, kind, position, created, raw_meta) in telemetry {
        if let Some(&idx) = idx_by_id.get(id.as_str()) {
            attach_telemetry(
                &mut items[idx],
                &kind,
                position,
                &api_time(created),
                raw_meta.as_deref(),
            );
        }
    }

    for item in items.iter_mut() {
        let subtitle = lineage.subtitle(
            &MediaRef {
                server_id: map_str(item, "serverId"),
                kind: map_str(item, "type"),
                parent_id: map_str(item, "parentId"),
            },
            map_str(item, "artist"),
        );
        item.insert("mediaSubtitle".to_owned(), Value::String(subtitle));

        if item.get("audioBitrateKbps").is_none_or(Value::is_null)
            && let Some(rate) = audio_only_bitrate(item)
        {
            item.insert("audioBitrateKbps".to_owned(), json!(rate));
        }
    }
    Ok(())
}

/// Appends one telemetry event to `item` and backfills the audio bitrate and
/// version name from the first (most recent) event that carries them.
fn attach_telemetry(
    item: &mut Map<String, Value>,
    kind: &str,
    position: i64,
    created: &str,
    raw_meta: Option<&str>,
) {
    let metadata = raw_meta
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap_or(Value::Null);

    if let Some(fields) = metadata.as_object() {
        if item.get("audioBitrateKbps").is_none_or(Value::is_null)
            && let Some(rate) = recorded_history_audio_bitrate(fields)
        {
            item.insert("audioBitrateKbps".to_owned(), json!(rate));
        }
        if item.get("versionName").is_none_or(Value::is_null)
            && let Some(name) = ["versionName", "edition", "mediaSourceName"]
                .into_iter()
                .filter_map(|key| fields.get(key).and_then(Value::as_str))
                .find(|name| !name.trim().is_empty())
        {
            item.insert("versionName".to_owned(), Value::String(name.to_owned()));
        }
    }

    if let Some(events) = item
        .get_mut("telemetryEvents")
        .and_then(Value::as_array_mut)
    {
        events.push(json!({
            "eventType": kind,
            "positionMs": position,
            "createdAt": created,
            "metadata": metadata,
        }));
    }
}

/// Identifies a played item whose parent titles must be resolved.
#[derive(Debug, Clone, Copy)]
pub struct MediaRef<'a> {
    /// Owning server ID.
    pub server_id: &'a str,
    /// Media type (`Episode`, `Audio`, etc.).
    pub kind: &'a str,
    /// Remote parent item ID, possibly empty.
    pub parent_id: &'a str,
}

/// Parents and grandparents of a page of media, loaded in at most two rounds of
/// queries regardless of the number of items.
#[derive(Debug, Default)]
pub struct MediaLineage {
    media: HashMap<MediaKey, ParentMeta>,
}

impl MediaLineage {
    /// Loads the parents of every item in `refs`, then the series of episodes.
    pub async fn load<'a>(
        db: &Database,
        access: &SqlFilterClause,
        refs: impl Iterator<Item = MediaRef<'a>>,
    ) -> Self {
        // `true` when at least one child is an episode and needs its series too.
        let mut parents: HashMap<MediaKey, bool> = HashMap::new();
        for media in refs.filter(|media| !media.parent_id.is_empty()) {
            *parents
                .entry((media.server_id.to_owned(), media.parent_id.to_owned()))
                .or_default() |= media.kind == "Episode";
        }
        let keys: Vec<MediaKey> = parents.keys().cloned().collect();
        let mut media = fetch_media_parents_batch(db, access, &keys).await;

        let grandparents: HashSet<MediaKey> = parents
            .into_iter()
            .filter(|(_, has_episode)| *has_episode)
            .filter_map(|(key, _)| {
                let (_, grandparent, _) = media.get(&key)?;
                (!grandparent.is_empty()).then(|| (key.0, grandparent.clone()))
            })
            .filter(|key| !media.contains_key(key))
            .collect();
        let keys: Vec<MediaKey> = grandparents.into_iter().collect();
        media.extend(fetch_media_parents_batch(db, access, &keys).await);
        Self { media }
    }

    /// Formats `Series — Season`, `Artist — Album`, or the plain parent title.
    pub fn subtitle(&self, media: &MediaRef<'_>, artist: &str) -> String {
        let (parent_title, grandparent_id, parent_artist) =
            self.find(media.server_id, media.parent_id);
        let grandparent_title = if media.kind == "Episode" {
            self.find(media.server_id, grandparent_id).0
        } else {
            ""
        };
        format_media_subtitle(
            media.kind,
            parent_title,
            grandparent_title,
            artist,
            parent_artist,
        )
    }

    fn find(&self, server_id: &str, id: &str) -> (&str, &str, &str) {
        if id.is_empty() {
            return ("", "", "");
        }
        self.media
            .get(&(server_id.to_owned(), id.to_owned()))
            .map_or(("", "", ""), |(title, parent, artist)| {
                (title, parent, artist)
            })
    }
}

async fn fetch_telemetry_batch(
    db: &Database,
    ids: &[String],
) -> Result<Vec<TelemetryRow>, sqlx::Error> {
    const BRANCH: &str = r#"SELECT * FROM (SELECT t."playbackId",t."eventType",t."positionMs",CAST(t."createdAt" AS TEXT) AS "createdAt",t."metadata" FROM "TelemetryEvent" t JOIN "PlaybackHistory" p ON p."id"=t."playbackId" AND p."serverId"=t."serverId" WHERE t."playbackId"=? ORDER BY t."createdAt" DESC,t."id" DESC LIMIT 200) event_page"#;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let queries = vec![BRANCH; ids.len()];
    let raw_sql = format!(
        r#"{} ORDER BY "createdAt" DESC"#,
        queries.join(" UNION ALL ")
    );
    let sql = db.bind(&raw_sql);
    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for id in ids {
                q = q.bind(id);
            }
            q.fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for id in ids {
                q = q.bind(id);
            }
            q.fetch_all(pool).await
        }
    }
}

async fn fetch_media_parents_batch(
    db: &Database,
    access: &SqlFilterClause,
    keys: &[(String, String)],
) -> HashMap<(String, String), ParentMeta> {
    let mut out = HashMap::new();
    if keys.is_empty() {
        return out;
    }

    for chunk in keys.chunks(200) {
        let pair_clauses = vec![r#"(m."serverId"=? AND m."jellyfinMediaId"=?)"#; chunk.len()];
        let raw_sql = format!(
            r#"SELECT m."serverId", m."jellyfinMediaId", COALESCE(m."title",''), COALESCE(m."parentId",''), COALESCE(m."artist",'') FROM "Media" m WHERE ({}) AND ({})"#,
            pair_clauses.join(" OR "),
            access.clause
        );
        let sql = db.bind(&raw_sql);
        let rows: Vec<(String, String, String, String, String)> = match db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
                for (sid, jid) in chunk {
                    q = q.bind(sid).bind(jid);
                }
                for arg in &access.args {
                    q = q.bind(arg);
                }
                q.fetch_all(pool).await.unwrap_or_default()
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
                for (sid, jid) in chunk {
                    q = q.bind(sid).bind(jid);
                }
                for arg in &access.args {
                    q = q.bind(arg);
                }
                q.fetch_all(pool).await.unwrap_or_default()
            }
        };
        for (sid, jid, title, parent_id, artist) in rows {
            out.entry((sid, jid)).or_insert((title, parent_id, artist));
        }
    }
    out
}

/// Formats `Series — Season`, `Artist — Album`, or the plain parent title.
pub(crate) fn format_media_subtitle(
    kind: &str,
    parent_title: &str,
    grandparent_title: &str,
    artist: &str,
    parent_artist: &str,
) -> String {
    if kind == "Episode" {
        return match (grandparent_title.is_empty(), parent_title.is_empty()) {
            (false, false) => format!("{grandparent_title} — {parent_title}"),
            (false, true) => grandparent_title.to_owned(),
            (true, _) => parent_title.to_owned(),
        };
    }
    if matches!(kind, "Audio" | "Track") {
        let resolved_artist = if artist.is_empty() {
            parent_artist
        } else {
            artist
        };
        return match (resolved_artist.is_empty(), parent_title.is_empty()) {
            (false, false) => format!("{resolved_artist} — {parent_title}"),
            (false, true) => resolved_artist.to_owned(),
            (true, _) => parent_title.to_owned(),
        };
    }
    parent_title.to_owned()
}

/// Extracts an explicit positive audio bitrate (in kbps) from a telemetry
/// event's JSON metadata, ignoring unqualified video/combined `bitrate` fields.
pub fn recorded_history_audio_bitrate(metadata: &Map<String, Value>) -> Option<f64> {
    let positive = |val: Option<&Value>| -> Option<f64> {
        let rate = val?.as_f64()?;
        (rate > 0.0 && rate.is_finite()).then_some(rate)
    };
    if let Some(rate) = positive(metadata.get("audioBitrateKbps")) {
        return Some(rate);
    }
    if let Some(mut rate) = positive(metadata.get("audioBitrate")) {
        if rate >= 10_000.0 {
            rate /= 1000.0;
        }
        return Some(rate);
    }
    if let Some(stream) = metadata.get("audioStream").and_then(Value::as_object) {
        for key in ["BitRate", "bitRate", "bitrate"] {
            if let Some(rate) = positive(stream.get(key)) {
                return Some(rate / 1000.0);
            }
        }
    }
    None
}

/// Reads a string field, treating missing and non-string values as empty.
pub(crate) fn map_str<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("")
}
