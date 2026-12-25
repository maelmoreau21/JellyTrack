//! Admin media cleanup overview (`GET /api/admin/cleanup`) and stale movie
//! deletion (`POST /api/admin/cleanup/delete-stale-movies`).
//!
//! Mirrors Go's `adminCleanup`, `recoveredDeleteStaleMovies` (`admin_recovery.go`),
//! and `cleanupCategories` (`navigation_cleanup.go`).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_auth::Principal;
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, format_utc, parse_time};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

const MAX_DELETE_BODY: usize = 16_384;
const DELETE_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

type CleanupMediaRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    String,
    String,
    String,
);
type CleanupHistRow = (String, String, i64, Option<String>);
type StaleLookupRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    bool,
    String,
    i64,
    i64,
);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupMediaItem {
    id: String,
    server_id: String,
    jellyfin_media_id: String,
    title: String,
    #[serde(rename = "type")]
    media_type: String,
    library_name: String,
    resolution: String,
    created_at: String,
    duration_ms: i64,
    size: i64,
    max_completion: f64,
    last_played: String,
    date_added: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicate_group: Option<String>,
    #[serde(skip)]
    parent_id: String,
    #[serde(skip)]
    collection_type: String,
    #[serde(skip)]
    best_watched: i64,
}

/// `GET /api/admin/cleanup`
#[allow(clippy::too_many_lines)]
pub async fn admin_cleanup(State(state): State<AppState>) -> Response {
    let media_sql = r#"SELECT "id","serverId","jellyfinMediaId","title","type",
                              COALESCE("libraryName",''), COALESCE("resolution",''),
                              CAST("createdAt" AS TEXT),
                              CAST(COALESCE("durationMs",0) AS BIGINT),
                              CAST(COALESCE("size",0) AS BIGINT),
                              COALESCE("parentId",''), COALESCE("collectionType",''),
                              COALESCE(CAST("dateAdded" AS TEXT),'')
                       FROM "Media""#;

    let rows: Vec<CleanupMediaRow> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(media_sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les médias.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query_as(media_sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les médias.",
                );
            }
        },
    };

    let mut items: HashMap<String, CleanupMediaItem> = HashMap::with_capacity(rows.len());
    let mut by_jellyfin: HashMap<(String, String), (String, String)> =
        HashMap::with_capacity(rows.len());

    for (
        id,
        server_id,
        jellyfin_media_id,
        title,
        media_type,
        library_name,
        resolution,
        created_at,
        duration_ms,
        size,
        parent_id,
        collection_type,
        raw_date_added,
    ) in rows
    {
        let date_added = parse_time(&raw_date_added).map_or(raw_date_added, format_utc);
        by_jellyfin.insert(
            (server_id.clone(), jellyfin_media_id.clone()),
            (title.clone(), parent_id.clone()),
        );
        items.insert(
            id.clone(),
            CleanupMediaItem {
                id,
                server_id,
                jellyfin_media_id,
                title,
                media_type,
                library_name,
                resolution,
                created_at,
                duration_ms,
                size,
                max_completion: 0.0,
                last_played: String::new(),
                date_added,
                duplicate_group: None,
                parent_id,
                collection_type,
                best_watched: 0,
            },
        );
    }

    let hist_sql = r#"SELECT "mediaId",
                             COALESCE("userId",'anonymous'),
                             CAST(COALESCE(SUM(CASE WHEN "durationWatched">0 THEN "durationWatched" ELSE 0 END),0) AS BIGINT),
                             CAST(MAX(CASE WHEN "durationWatched">0 THEN "startedAt" END) AS TEXT)
                      FROM "PlaybackHistory"
                      GROUP BY "mediaId", COALESCE("userId",'anonymous')"#;
    let hist_rows: Vec<CleanupHistRow> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(hist_sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les médias.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query_as(hist_sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les médias.",
                );
            }
        },
    };

    for (media_id, _user_id, watched, last) in hist_rows {
        if let Some(item) = items.get_mut(&media_id) {
            if watched > item.best_watched {
                item.best_watched = watched;
            }
            if let Some(last_str) = last
                && last_str > item.last_played
            {
                item.last_played = last_str;
            }
        }
    }

    let rules = load_completion_rules(&state.db).await;

    let mut groups: HashMap<String, Vec<CleanupMediaItem>> = HashMap::new();
    let mut abandoned: Vec<CleanupMediaItem> = Vec::new();

    for item in items.values_mut() {
        if item.media_type == "Movie" || item.media_type == "Series" {
            let key = format!(
                "{}:{}",
                item.media_type,
                normalize_title_separators(&item.title)
            );
            groups.entry(key).or_default().push(item.clone());
        }

        if item.duration_ms > 0
            && item.best_watched > 0
            && matches!(item.media_type.as_str(), "Movie" | "Episode" | "Audio")
        {
            #[allow(clippy::cast_precision_loss)]
            let completion =
                ((item.best_watched as f64) * 100_000.0 / (item.duration_ms as f64)).min(100.0);
            item.max_completion = completion;

            if is_cleanup_abandoned(item, &rules) {
                let mut cloned = item.clone();
                if let Some((parent_title, gp_id)) =
                    by_jellyfin.get(&(cloned.server_id.clone(), cloned.parent_id.clone()))
                {
                    cloned.title = format!("{parent_title} — {}", cloned.title);
                    if cloned.media_type == "Episode"
                        && let Some((gp_title, _)) =
                            by_jellyfin.get(&(cloned.server_id.clone(), gp_id.clone()))
                    {
                        cloned.title = format!("{gp_title} — {}", cloned.title);
                    }
                }
                abandoned.push(cloned);
            }
        }
    }

    let mut duplicates: Vec<CleanupMediaItem> = Vec::new();
    for group in groups.into_values() {
        if group.len() > 1 {
            for mut m in group {
                m.duplicate_group =
                    Some(format!("{}:{}", m.media_type, m.title.trim()).to_ascii_lowercase());
                duplicates.push(m);
            }
        }
    }

    abandoned.sort_by(|a, b| {
        a.max_completion
            .total_cmp(&b.max_completion)
            .then_with(|| a.id.cmp(&b.id))
    });
    duplicates.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));

    // Never-watched candidate roots (ghost media added > 30 days ago).
    let eligible_sql = r#"WITH played AS (
                              SELECT DISTINCT m."id", m."serverId", m."parentId"
                              FROM "PlaybackHistory" p
                              JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
                          ), parents AS (
                              SELECT m."id", m."serverId", m."parentId"
                              FROM played c
                              JOIN "Media" m ON m."serverId"=c."serverId" AND m."jellyfinMediaId"=c."parentId"
                              UNION
                              SELECT m."id", m."serverId", m."parentId"
                              FROM played c
                              JOIN "Media" m ON m."serverId"=c."serverId" AND m."id"=c."parentId"
                          ), watched AS (
                              SELECT "id" FROM played
                              UNION
                              SELECT "id" FROM parents
                              UNION
                              SELECT m."id" FROM parents c JOIN "Media" m ON m."serverId"=c."serverId" AND m."jellyfinMediaId"=c."parentId"
                              UNION
                              SELECT m."id" FROM parents c JOIN "Media" m ON m."serverId"=c."serverId" AND m."id"=c."parentId"
                          )
                          SELECT m."id"
                          FROM "Media" m
                          WHERE m."type" IN ('Movie','Series','MusicAlbum')
                            AND NOT EXISTS (SELECT 1 FROM watched p WHERE p."id"=m."id")"#;

    let eligible_ids: Vec<String> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_scalar(eligible_sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les lectures.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query_scalar(eligible_sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les lectures.",
                );
            }
        },
    };

    let now = Utc::now();
    let cutoff_30d = now - ChronoDuration::days(30);
    let stale_movie_cutoff = now - ChronoDuration::days(730);
    let mut ghosts: Vec<CleanupMediaItem> = Vec::new();
    let mut total_recoverable: i64 = 0;

    for id in eligible_ids {
        if let Some(m) = items.get(&id) {
            let added_str = if m.date_added.is_empty() {
                &m.created_at
            } else {
                &m.date_added
            };
            if let Ok(ts) = parse_time(added_str)
                && ts < cutoff_30d
            {
                total_recoverable += m.size;
                ghosts.push(m.clone());
            }
        }
    }

    ghosts.sort_by(|a, b| {
        let da = if a.date_added.is_empty() {
            &a.created_at
        } else {
            &a.date_added
        };
        let db = if b.date_added.is_empty() {
            &b.created_at
        } else {
            &b.date_added
        };
        da.cmp(db)
    });

    let mut recommended: Vec<CleanupMediaItem> = Vec::new();
    let mut recommend_size: i64 = 0;
    for m in &ghosts {
        if recommended.len() >= 10 {
            break;
        }
        let added_str = if m.date_added.is_empty() {
            &m.created_at
        } else {
            &m.date_added
        };
        if m.media_type == "Movie"
            && let Ok(ts) = parse_time(added_str)
            && ts < stale_movie_cutoff
        {
            recommend_size += m.size;
            recommended.push(m.clone());
        }
    }

    json_response(
        StatusCode::OK,
        &json!({
            "ghostMedia": ghosts,
            "abandonedMedia": abandoned,
            "duplicateMedia": duplicates,
            "totalRecoverableSizeBytes": total_recoverable,
            "staleMoviesRecommendation": {
                "media": recommended,
                "count": recommended.len(),
                "totalSizeBytes": recommend_size,
            },
        }),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteStaleMoviesBody {
    #[serde(default)]
    media_ids: Vec<String>,
    #[serde(default)]
    confirmation: String,
}

struct SelectedStaleMovie {
    id: String,
    title: String,
    jmid: String,
    server_url: String,
    api_key: String,
}

/// `POST /api/admin/cleanup/delete-stale-movies`
#[allow(clippy::too_many_lines)]
pub async fn delete_stale_movies(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_DELETE_BODY {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let mut de = serde_json::Deserializer::from_slice(&body);
    let Ok(parsed) = DeleteStaleMoviesBody::deserialize(&mut de) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };
    if de.end().is_err() {
        return json_error(StatusCode::BAD_REQUEST, "Un objet JSON unique est requis.");
    }

    if parsed.confirmation != "DELETE" || parsed.media_ids.is_empty() || parsed.media_ids.len() > 25
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Confirmation DELETE et sélection de 1 à 25 films requises.",
        );
    }

    let cutoff = Utc::now() - ChronoDuration::days(730);
    let lookup_sql = state.db.bind(
        r#"SELECT m."id", m."title", m."jellyfinMediaId", m."type",
                  COALESCE(NULLIF(CAST(m."dateAdded" AS TEXT),''), CAST(m."createdAt" AS TEXT)),
                  s."url", COALESCE(s."jellyfinApiKey",''), s."isActive", s."jellyfinServerId",
                  CAST((SELECT COUNT(*) FROM "PlaybackHistory" p WHERE p."mediaId"=m."id") AS BIGINT),
                  CAST((SELECT COUNT(*) FROM "ActiveStream" a WHERE a."mediaId"=m."id") AS BIGINT)
           FROM "Media" m
           JOIN "Server" s ON s."id"=m."serverId"
           WHERE m."id"=?"#,
    );

    let mut selection: Vec<SelectedStaleMovie> = Vec::with_capacity(parsed.media_ids.len());
    let mut seen: HashSet<String> = HashSet::with_capacity(parsed.media_ids.len());

    for id in &parsed.media_ids {
        if id.trim().is_empty() || !seen.insert(id.clone()) {
            return json_error(StatusCode::BAD_REQUEST, "Sélection invalide ou dupliquée.");
        }

        let row: Option<StaleLookupRow> = match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(&lookup_sql)
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&lookup_sql)
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };

        let Some((
            mid,
            title,
            jmid,
            kind,
            date_str,
            server_url,
            mut api_key,
            enabled,
            jf_server,
            plays,
            active,
        )) = row
        else {
            return json_error(
                StatusCode::BAD_REQUEST,
                "La sélection contient un média non éligible.",
            );
        };

        let added = parse_time(&date_str).ok();
        if kind != "Movie"
            || added.is_none_or(|ts| ts >= cutoff)
            || plays > 0
            || active > 0
            || !enabled
            || jmid.is_empty()
        {
            return json_error(
                StatusCode::BAD_REQUEST,
                "La sélection contient un média non éligible.",
            );
        }

        if api_key.is_empty() && jf_server == "master" {
            api_key = std::env::var("JELLYFIN_API_KEY").unwrap_or_default();
        }
        if api_key.is_empty() {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Clé Jellyfin du serveur cible manquante.",
            );
        }
        if validate_safe_server_url(&server_url).is_err() {
            return json_error(StatusCode::BAD_REQUEST, "URL Jellyfin invalide.");
        }

        selection.push(SelectedStaleMovie {
            id: mid,
            title,
            jmid,
            server_url,
            api_key,
        });
    }

    let audit_details = json!({ "mediaIds": parsed.media_ids });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "cleanup.stale_movies.delete_requested",
        None,
        Some(&audit_details),
    )
    .await;

    let Ok(client) = reqwest::Client::builder()
        .timeout(DELETE_REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de contacter Jellyfin.",
        );
    };

    let recheck_sql = state.db.bind(
        r#"SELECT CAST((SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId"=?) + (SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=?) AS BIGINT)"#,
    );
    let delete_sql = state.db.bind(r#"DELETE FROM "Media" WHERE "id"=?"#);

    let mut deleted_ids: Vec<String> = Vec::new();
    let mut deleted_titles: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();

    for m in selection {
        let plays_now: Result<i64, sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(&recheck_sql)
                    .bind(&m.id)
                    .bind(&m.id)
                    .fetch_one(pool)
                    .await
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(&recheck_sql)
                    .bind(&m.id)
                    .bind(&m.id)
                    .fetch_one(pool)
                    .await
            }
        };
        if plays_now.is_err() || plays_now.unwrap_or(1) > 0 {
            failed.push(json!({
                "id": m.id,
                "title": m.title,
                "reason": "Le média a été lu depuis la validation.",
            }));
            continue;
        }

        let escaped: String = url::form_urlencoded::byte_serialize(m.jmid.as_bytes()).collect();
        let target_url = format!("{}/Items/{escaped}", m.server_url.trim_end_matches('/'));
        let Ok(resp) = client
            .delete(&target_url)
            .header("X-Emby-Token", &m.api_key)
            .send()
            .await
        else {
            failed.push(json!({
                "id": m.id,
                "title": m.title,
                "reason": "Jellyfin inaccessible.",
            }));
            continue;
        };

        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            failed.push(json!({
                "id": m.id,
                "title": m.title,
                "reason": format!("Jellyfin HTTP {status}"),
            }));
            continue;
        }

        let del_res = match &state.db {
            Database::Sqlite(pool) => sqlx::query(&delete_sql)
                .bind(&m.id)
                .execute(pool)
                .await
                .map(|_| ()),
            Database::Postgres(pool) => sqlx::query(&delete_sql)
                .bind(&m.id)
                .execute(pool)
                .await
                .map(|_| ()),
        };
        if del_res.is_err() {
            failed.push(json!({
                "id": m.id,
                "title": m.title,
                "reason": "Suppression Jellyfin réussie ; réconciliation locale nécessaire.",
            }));
            continue;
        }

        deleted_ids.push(m.id);
        deleted_titles.push(m.title);
    }

    json_response(
        StatusCode::OK,
        &json!({
            "deletedCount": deleted_ids.len(),
            "deletedIds": deleted_ids,
            "deletedTitles": deleted_titles,
            "failed": failed,
        }),
    )
}

async fn load_completion_rules(db: &Database) -> Value {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };
    raw.flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("completionRules").cloned())
        .unwrap_or(Value::Null)
}

fn normalize_title_separators(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut prev_space = false;
    for ch in title.trim().to_ascii_lowercase().chars() {
        let is_sep = ch.is_whitespace() || matches!(ch, '-' | '_' | '.' | ':');
        if is_sep {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn is_cleanup_abandoned(item: &CleanupMediaItem, rules: &Value) -> bool {
    let key = if item.collection_type.is_empty() {
        match item.media_type.as_str() {
            "Movie" => "movies".to_owned(),
            "Episode" => "tvshows".to_owned(),
            "Audio" => "music".to_owned(),
            _ => String::new(),
        }
    } else {
        item.collection_type.to_ascii_lowercase()
    };

    let rule = rules
        .get("libraries")
        .and_then(|libs| libs.get(&key))
        .or_else(|| rules.get(&key));

    if let Some(enabled) = rule
        .and_then(|r| r.get("completionEnabled"))
        .and_then(Value::as_bool)
        && !enabled
    {
        return false;
    }

    let clamp = |v: f64| v.round().clamp(0.0, 100.0);
    let mut completed = if key == "music" { 60.0 } else { 80.0 };
    if let Some(c) = rule
        .and_then(|r| r.get("completedThreshold"))
        .and_then(Value::as_f64)
    {
        completed = clamp(c);
    }
    completed = completed.max(1.0);

    let mut partial = if key == "music" { 30.0 } else { 20.0 };
    if let Some(p) = rule
        .and_then(|r| r.get("partialThreshold"))
        .and_then(Value::as_f64)
    {
        partial = clamp(p);
    }
    partial = partial.min(completed - 1.0).max(1.0);

    let mut abandoned = if key == "music" { 12.0 } else { 10.0 };
    if let Some(a) = rule
        .and_then(|r| r.get("abandonedThreshold"))
        .and_then(Value::as_f64)
    {
        abandoned = clamp(a);
    }
    abandoned = abandoned.min(partial - 1.0).max(0.0);

    item.max_completion < completed
        && item.max_completion < partial
        && item.max_completion >= abandoned
}
