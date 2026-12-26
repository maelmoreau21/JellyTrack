//! Stale movie deletion (`POST /api/admin/cleanup/delete-stale-movies`).

use std::collections::HashSet;
use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_auth::Principal;
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, parse_time};
use jellytrack_jellyfin::http::upstream_client;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::multiserver::server_endpoint;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

const MAX_DELETE_BODY: usize = 16_384;
const DELETE_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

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
pub async fn delete_stale_movies(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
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

    let selection = match validate_stale_selection(&state.db, &parsed.media_ids).await {
        Ok(items) => items,
        Err((status, msg)) => return json_error(status, msg),
    };

    let audit_details = json!({ "mediaIds": parsed.media_ids });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "cleanup.stale_movies.delete_requested",
        None,
        Some(&audit_details),
    )
    .await;

    let mut deleted_ids: Vec<String> = Vec::new();
    let mut deleted_titles: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for movie in selection {
        match delete_movie(&state.db, &movie).await {
            Ok(()) => {
                deleted_ids.push(movie.id);
                deleted_titles.push(movie.title);
            }
            Err(reason) => failed.push(json!({
                "id": movie.id,
                "title": movie.title,
                "reason": reason,
            })),
        }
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

/// Deletes one movie from its server, then from the local catalogue.
async fn delete_movie(db: &Database, movie: &SelectedStaleMovie) -> Result<(), String> {
    if !is_still_unwatched(db, &movie.id).await {
        return Err("Le média a été lu depuis la validation.".to_owned());
    }

    let target = server_endpoint(&movie.server_url, &["Items", &movie.jmid])
        .ok_or("URL Jellyfin invalide.")?;
    let response = upstream_client(&target)
        .map_err(|_| "Jellyfin inaccessible.")?
        .delete(target)
        .timeout(DELETE_REQUEST_TIMEOUT)
        .header("X-Emby-Token", &movie.api_key)
        .send()
        .await
        .map_err(|_| "Jellyfin inaccessible.")?;
    if !response.status().is_success() {
        return Err(format!("Jellyfin HTTP {}", response.status().as_u16()));
    }

    let sql = db.bind(r#"DELETE FROM "Media" WHERE "id"=?"#);
    let deleted = match db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&movie.id)
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&movie.id)
            .execute(pool)
            .await
            .map(|_| ()),
    };
    deleted
        .map_err(|_| "Suppression Jellyfin réussie ; réconciliation locale nécessaire.".to_owned())
}

/// Reports whether nobody has played the movie; a failed check counts as played.
async fn is_still_unwatched(db: &Database, id: &str) -> bool {
    let sql = db.bind(
        r#"SELECT CAST((SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId"=?) + (SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=?) AS BIGINT)"#,
    );
    let plays: Result<i64, sqlx::Error> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(id)
                .bind(id)
                .fetch_one(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(id)
                .bind(id)
                .fetch_one(pool)
                .await
        }
    };
    plays.is_ok_and(|count| count == 0)
}

async fn validate_stale_selection(
    db: &Database,
    media_ids: &[String],
) -> Result<Vec<SelectedStaleMovie>, (StatusCode, &'static str)> {
    let cutoff = Utc::now() - ChronoDuration::days(730);
    let lookup_sql = db.bind(
        r#"SELECT m."id", m."title", m."jellyfinMediaId", m."type",
                  COALESCE(NULLIF(CAST(m."dateAdded" AS TEXT),''), CAST(m."createdAt" AS TEXT)),
                  s."url", COALESCE(s."jellyfinApiKey",''), s."isActive", s."jellyfinServerId",
                  CAST((SELECT COUNT(*) FROM "PlaybackHistory" p WHERE p."mediaId"=m."id") AS BIGINT),
                  CAST((SELECT COUNT(*) FROM "ActiveStream" a WHERE a."mediaId"=m."id") AS BIGINT)
           FROM "Media" m
           JOIN "Server" s ON s."id"=m."serverId"
           WHERE m."id"=?"#,
    );

    let mut selection: Vec<SelectedStaleMovie> = Vec::with_capacity(media_ids.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(media_ids.len());

    for id in media_ids {
        if id.trim().is_empty() || !seen.insert(id.as_str()) {
            return Err((StatusCode::BAD_REQUEST, "Sélection invalide ou dupliquée."));
        }

        let row: Option<StaleLookupRow> = match db {
            Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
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
            return Err((
                StatusCode::BAD_REQUEST,
                "La sélection contient un média non éligible.",
            ));
        };

        let added = parse_time(&date_str).ok();
        if kind != "Movie"
            || added.is_none_or(|ts| ts >= cutoff)
            || plays > 0
            || active > 0
            || !enabled
            || jmid.is_empty()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                "La sélection contient un média non éligible.",
            ));
        }

        if api_key.is_empty() && jf_server == "master" {
            api_key = std::env::var("JELLYFIN_API_KEY").unwrap_or_default();
        }
        if api_key.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "Clé Jellyfin du serveur cible manquante.",
            ));
        }
        if validate_safe_server_url(&server_url).is_err() {
            return Err((StatusCode::BAD_REQUEST, "URL Jellyfin invalide."));
        }

        selection.push(SelectedStaleMovie {
            id: mid,
            title,
            jmid,
            server_url,
            api_key,
        });
    }

    Ok(selection)
}
