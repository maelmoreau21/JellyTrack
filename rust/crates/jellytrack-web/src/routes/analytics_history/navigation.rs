//! Navigation presentation context (`GET /api/navigation`) and admin cleanup
//! media categorization helpers.
//!
//! Mirrors Go's `internal/api/navigation.go` and `navigation_cleanup.go`.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use jellytrack_auth::AuthenticatedPrincipal;
use jellytrack_db::Database;
use jellytrack_stats::filter::configured_timezone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;

use crate::responses::{json_error, json_response};
use crate::state::AppState;

/// `GET /api/navigation` (user-protected).
///
/// Exposes only presentation context (`multiServer`, `wrappedVisible`,
/// `appVersion`), never administrator settings or secrets.
pub async fn navigation_handler(
    State(state): State<AppState>,
    _principal: AuthenticatedPrincipal,
) -> Response {
    let settings_sql = r#"SELECT "wrappedVisible", "wrappedPeriodEnabled", "wrappedStartMonth", "wrappedStartDay", "wrappedEndMonth", "wrappedEndDay" FROM "GlobalSettings" WHERE "id"='global'"#;

    let wrapped = match fetch_wrapped_settings(&state.db, settings_sql).await {
        Some((visible, period, sm, sd, em, ed)) => {
            let is_visible = visible.unwrap_or(true);
            if is_visible && period.unwrap_or(true) {
                let tz = configured_timezone();
                let now = Utc::now().with_timezone(&tz);
                historical_wrapped_visible(
                    &now,
                    sm.unwrap_or(0),
                    sd.unwrap_or(0),
                    em.unwrap_or(0),
                    ed.unwrap_or(0),
                )
            } else {
                is_visible
            }
        }
        None => true,
    };

    let version = std::env::var("APP_VERSION")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "dev")
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());

    let servers_sql = r#"SELECT COUNT(*) FROM "Server""#;
    let servers: Result<i64, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(servers_sql).fetch_one(pool).await,
        Database::Postgres(pool) => sqlx::query_scalar(servers_sql).fetch_one(pool).await,
    };
    let Ok(servers) = servers else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les serveurs.",
        );
    };

    json_response(
        StatusCode::OK,
        &json!({
            "multiServer": servers >= 2,
            "wrappedVisible": wrapped,
            "appVersion": version,
        }),
    )
}

type WrappedSettingsRow = (
    Option<bool>,
    Option<bool>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
);

async fn fetch_wrapped_settings(db: &Database, sql: &str) -> Option<WrappedSettingsRow> {
    match db {
        Database::Sqlite(pool) => {
            let row = sqlx::query(sql).fetch_optional(pool).await.ok()??;
            Some((
                row.try_get(0).ok().flatten(),
                row.try_get(1).ok().flatten(),
                row.try_get(2).ok().flatten(),
                row.try_get(3).ok().flatten(),
                row.try_get(4).ok().flatten(),
                row.try_get(5).ok().flatten(),
            ))
        }
        Database::Postgres(pool) => {
            let row = sqlx::query(sql).fetch_optional(pool).await.ok()??;
            Some((
                row.try_get(0).ok().flatten(),
                row.try_get(1).ok().flatten(),
                row.try_get(2).ok().flatten(),
                row.try_get(3).ok().flatten(),
                row.try_get(4).ok().flatten(),
                row.try_get(5).ok().flatten(),
            ))
        }
    }
}

/// Evaluates whether the Wrapped banner is visible for `now`, matching Go's
/// `historicalWrappedVisible` (including midnight on the last day and
/// current-year anchor for periods spanning December -> January).
pub fn historical_wrapped_visible<Tz: TimeZone>(
    now: &DateTime<Tz>,
    sm: i32,
    sd: i32,
    em: i32,
    ed: i32,
) -> bool {
    let sm = if sm == 0 { 12 } else { sm };
    let sd = if sd == 0 { 1 } else { sd };
    let em = if em == 0 { 1 } else { em };
    let ed = if ed == 0 { 31 } else { ed };

    let year = now.year();
    let end_year = if em < sm { year + 1 } else { year };

    let Some(start_date) = NaiveDate::from_ymd_opt(
        year,
        u32::try_from(sm).unwrap_or(12),
        u32::try_from(sd).unwrap_or(1),
    ) else {
        return false;
    };
    let Some(end_date) = NaiveDate::from_ymd_opt(
        end_year,
        u32::try_from(em).unwrap_or(1),
        u32::try_from(ed).unwrap_or(31),
    ) else {
        return false;
    };

    let Some(start_naive) = start_date.and_hms_opt(0, 0, 0) else {
        return false;
    };
    let Some(end_naive) = end_date.and_hms_opt(0, 0, 0) else {
        return false;
    };

    let tz = now.timezone();
    let Some(start) = tz.from_local_datetime(&start_naive).earliest() else {
        return false;
    };
    let Some(end) = tz.from_local_datetime(&end_naive).earliest() else {
        return false;
    };

    *now >= start && *now <= end
}

/// Media entry returned in admin cleanup abandoned/duplicate lists.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupNavigationMedia {
    /// Internal media ID.
    pub id: String,
    /// Owning server ID.
    pub server_id: String,
    /// Jellyfin media ID.
    pub jellyfin_media_id: String,
    /// Media title (prefixed with series/season for abandoned episodes).
    pub title: String,
    /// Media type (`"Movie"`, `"Series"`, `"Episode"`, `"Audio"`, ...).
    #[serde(rename = "type")]
    pub media_type: String,
    /// Library display name.
    pub library_name: String,
    /// Resolution label.
    pub resolution: String,
    /// Creation timestamp string.
    pub created_at: String,
    /// Runtime in milliseconds.
    pub duration_ms: i64,
    /// File size in bytes.
    pub size: i64,
    /// Maximum cumulative completion percentage across users.
    pub max_completion: f64,
    /// Most recent watch timestamp string.
    pub last_played: String,
    /// Optional collection type (used for completion rule lookup, omitted from JSON).
    #[serde(skip)]
    pub collection_type: String,
}

struct CleanupMediaRow {
    item: CleanupNavigationMedia,
    parent: String,
    best_watched: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CleanupCompletionRule {
    completion_enabled: Option<bool>,
    completed_threshold: Option<f64>,
    partial_threshold: Option<f64>,
    abandoned_threshold: Option<f64>,
}

/// Lists abandoned and duplicate media categories for `GET /api/admin/cleanup`.
pub async fn cleanup_categories(
    db: &Database,
) -> Result<(Vec<CleanupNavigationMedia>, Vec<CleanupNavigationMedia>), sqlx::Error> {
    let media_sql = r#"SELECT "id","serverId","jellyfinMediaId","title","type",COALESCE("libraryName",''),COALESCE("resolution",''),CAST("createdAt" AS TEXT),COALESCE("durationMs",0),COALESCE("size",0),COALESCE("parentId",''),COALESCE("collectionType",'') FROM "Media""#;

    let media_rows = fetch_cleanup_media_rows(db, media_sql).await?;
    let mut items: HashMap<String, CleanupMediaRow> = HashMap::with_capacity(media_rows.len());
    let mut by_jellyfin: HashMap<String, (String, String)> =
        HashMap::with_capacity(media_rows.len());

    for row in media_rows {
        let jf_key = format!("{}\0{}", row.item.server_id, row.item.jellyfin_media_id);
        by_jellyfin.insert(jf_key, (row.item.title.clone(), row.parent.clone()));
        items.insert(row.item.id.clone(), row);
    }

    let hist_sql = r#"SELECT "mediaId", COALESCE("userId",'anonymous'), CAST(COALESCE(SUM(CASE WHEN "durationWatched">0 THEN "durationWatched" ELSE 0 END), 0) AS BIGINT), CAST(MAX(CASE WHEN "durationWatched">0 THEN "startedAt" END) AS TEXT) FROM "PlaybackHistory" GROUP BY "mediaId", COALESCE("userId",'anonymous')"#;
    let hist_rows: Vec<(String, String, i64, Option<String>)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(hist_sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(hist_sql).fetch_all(pool).await?,
    };

    for (media_id, _user, watched, last) in hist_rows {
        if let Some(row) = items.get_mut(&media_id) {
            if watched > row.best_watched {
                row.best_watched = watched;
            }
            if let Some(ts) = last
                && ts > row.item.last_played
            {
                row.item.last_played = ts;
            }
        }
    }

    let rules = load_completion_rules(db).await;
    let mut groups: HashMap<String, Vec<CleanupNavigationMedia>> = HashMap::new();
    let mut abandoned = Vec::new();

    for row in items.values_mut() {
        let item = &mut row.item;
        if matches!(item.media_type.as_str(), "Movie" | "Series") {
            let normalized_title = normalize_duplicate_title(&item.title);
            let key = format!("{}:{normalized_title}", item.media_type);
            groups.entry(key).or_default().push(item.clone());
        }
        if item.duration_ms > 0
            && row.best_watched > 0
            && matches!(item.media_type.as_str(), "Movie" | "Episode" | "Audio")
        {
            #[allow(clippy::cast_precision_loss)]
            let pct =
                ((row.best_watched as f64) * 100_000.0 / (item.duration_ms as f64)).min(100.0);
            item.max_completion = pct;
            if cleanup_abandoned(item, rules.as_ref()) {
                let mut entry = item.clone();
                let parent_key = format!("{}\0{}", item.server_id, row.parent);
                if let Some((parent_title, parent_parent)) = by_jellyfin.get(&parent_key) {
                    entry.title = format!("{parent_title} — {}", entry.title);
                    if item.media_type == "Episode" {
                        let gp_key = format!("{}\0{parent_parent}", item.server_id);
                        if let Some((gp_title, _)) = by_jellyfin.get(&gp_key) {
                            entry.title = format!("{gp_title} — {}", entry.title);
                        }
                    }
                }
                abandoned.push(entry);
            }
        }
    }

    let mut duplicates = Vec::new();
    for group in groups.into_values() {
        if group.len() > 1 {
            duplicates.extend(group);
        }
    }

    abandoned.sort_by(|a, b| {
        a.max_completion
            .total_cmp(&b.max_completion)
            .then_with(|| a.id.cmp(&b.id))
    });
    duplicates.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));

    Ok((abandoned, duplicates))
}

/// Reports whether a media item falls into the abandoned completion band under
/// optional `completionRules` JSON settings.
pub fn cleanup_abandoned(
    item: &CleanupNavigationMedia,
    rules: Option<&serde_json::Map<String, Value>>,
) -> bool {
    let mut key = item.collection_type.to_ascii_lowercase();
    if key.is_empty() {
        key = match item.media_type.as_str() {
            "Movie" => "movies".to_owned(),
            "Episode" => "tvshows".to_owned(),
            "Audio" => "music".to_owned(),
            _ => String::new(),
        };
    }

    let (mut completed, mut partial, mut abandoned) = if key == "music" {
        (60.0_f64, 30.0_f64, 12.0_f64)
    } else {
        (80.0_f64, 20.0_f64, 10.0_f64)
    };

    let raw_rule = rules.and_then(|r| {
        r.get("libraries")
            .and_then(Value::as_object)
            .and_then(|libs| libs.get(&key))
            .or_else(|| r.get(&key))
    });

    if let Some(val) = raw_rule
        && let Ok(rule) = serde_json::from_value::<CleanupCompletionRule>(val.clone())
    {
        if rule.completion_enabled == Some(false) {
            return false;
        }
        let clamp = |v: f64| v.round().clamp(0.0, 100.0);
        if let Some(c) = rule.completed_threshold {
            completed = clamp(c);
        }
        completed = completed.max(1.0);
        if let Some(p) = rule.partial_threshold {
            partial = clamp(p);
        }
        partial = partial.min(completed - 1.0).max(1.0);
        if let Some(a) = rule.abandoned_threshold {
            abandoned = clamp(a);
        }
        abandoned = abandoned.min(partial - 1.0).max(0.0);
    }

    item.max_completion < completed
        && item.max_completion < partial
        && item.max_completion >= abandoned
}

fn normalize_duplicate_title(title: &str) -> String {
    let mut out = String::new();
    let mut in_sep = false;
    for ch in title.trim().to_ascii_lowercase().chars() {
        if ch.is_whitespace() || matches!(ch, '-' | '_' | '.' | ':') {
            if !in_sep {
                out.push(' ');
                in_sep = true;
            }
        } else {
            out.push(ch);
            in_sep = false;
        }
    }
    out
}

async fn load_completion_rules(db: &Database) -> Option<serde_json::Map<String, Value>> {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let parsed: Value = serde_json::from_str(&raw?).ok()?;
    parsed.get("completionRules")?.as_object().cloned()
}

async fn fetch_cleanup_media_rows(
    db: &Database,
    sql: &str,
) -> Result<Vec<CleanupMediaRow>, sqlx::Error> {
    match db {
        Database::Sqlite(pool) => {
            let rows = sqlx::query(sql).fetch_all(pool).await?;
            rows.iter().map(scan_cleanup_media_sqlite).collect()
        }
        Database::Postgres(pool) => {
            let rows = sqlx::query(sql).fetch_all(pool).await?;
            rows.iter().map(scan_cleanup_media_postgres).collect()
        }
    }
}

fn scan_cleanup_media_sqlite(r: &sqlx::sqlite::SqliteRow) -> Result<CleanupMediaRow, sqlx::Error> {
    Ok(CleanupMediaRow {
        item: CleanupNavigationMedia {
            id: r.try_get(0)?,
            server_id: r.try_get(1)?,
            jellyfin_media_id: r.try_get(2)?,
            title: r.try_get(3)?,
            media_type: r.try_get(4)?,
            library_name: r.try_get(5)?,
            resolution: r.try_get(6)?,
            created_at: r.try_get(7)?,
            duration_ms: r.try_get(8)?,
            size: r.try_get(9)?,
            max_completion: 0.0,
            last_played: String::new(),
            collection_type: r.try_get(11)?,
        },
        parent: r.try_get(10)?,
        best_watched: 0,
    })
}

fn scan_cleanup_media_postgres(r: &sqlx::postgres::PgRow) -> Result<CleanupMediaRow, sqlx::Error> {
    Ok(CleanupMediaRow {
        item: CleanupNavigationMedia {
            id: r.try_get(0)?,
            server_id: r.try_get(1)?,
            jellyfin_media_id: r.try_get(2)?,
            title: r.try_get(3)?,
            media_type: r.try_get(4)?,
            library_name: r.try_get(5)?,
            resolution: r.try_get(6)?,
            created_at: r.try_get(7)?,
            duration_ms: r.try_get(8)?,
            size: r.try_get(9)?,
            max_completion: 0.0,
            last_played: String::new(),
            collection_type: r.try_get(11)?,
        },
        parent: r.try_get(10)?,
        best_watched: 0,
    })
}
