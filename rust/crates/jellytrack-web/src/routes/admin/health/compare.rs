//! Multi-server comparison, inventory, and health score ranking
//! (`GET /api/admin/server-compare`).

use std::collections::HashMap;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use jellytrack_auth::extract_cookie;
use jellytrack_db::{Database, format_utc, parse_time};
use serde_json::{Value, json};

use crate::responses::{json_response, query_all, server_error};
use crate::routes::admin::health::{SPACED_TIME, admin_recovery_bind};
use crate::state::AppState;

type ServerCompareRow = (
    String,
    String,
    String,
    String,
    String,
    bool,
    i64,
    i64,
    i64,
    i64,
    i64,
);
type StreamTotals = (i64, i64, i64, Option<f64>);

struct ServerRow {
    id: String,
    name: String,
    jf_id: String,
    url: String,
    updated: String,
    active: bool,
}

impl ServerRow {
    /// Preference between two entries that share an address: the lowest rank wins.
    fn rank(&self) -> (i32, String) {
        let priority = match self.jf_id.trim().to_ascii_lowercase().as_str() {
            "master" => -10,
            "" => 5,
            _ => 0,
        };
        (priority, self.name.to_ascii_lowercase())
    }
}

/// Activity of one server over the last 24 hours.
struct ServerActivity {
    active: i64,
    plays: i64,
    hours: f64,
    score: i64,
    json: Value,
}

/// `GET /api/admin/server-compare`
pub async fn server_compare(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let Ok((servers, inventory)) = load_servers(&state.db).await else {
        return server_error("Impossible de lire les serveurs.");
    };
    let options = selectable_servers(servers);
    let public_options: Vec<Value> = options
        .iter()
        .map(|s| json!({ "id": s.id, "name": s.name }))
        .collect();

    if options.len() <= 1 {
        return json_response(
            StatusCode::OK,
            &json!({
                "multiServerEnabled": false,
                "selectableServers": public_options,
                "servers": [],
                "inventory": inventory,
            }),
        );
    }

    let (raw_scope, scope_source) = requested_scope(&headers, &uri);
    let mut selected: Vec<&str> = Vec::new();
    for id in raw_scope.split(',').map(str::trim) {
        if options.iter().any(|s| s.id == id) && !selected.contains(&id) {
            selected.push(id);
        }
    }

    let now = Utc::now();
    let mut ranking: Vec<ServerActivity> = Vec::new();
    for server in &options {
        if !selected.is_empty() && !selected.contains(&server.id.as_str()) {
            continue;
        }
        match load_activity(&state.db, server, now).await {
            Ok(activity) => ranking.push(activity),
            Err(_) => return server_error("Impossible de lire les lectures."),
        }
    }
    ranking.sort_by_key(|activity| std::cmp::Reverse(activity.score));
    let totals = json!({
        "activeStreams": ranking.iter().map(|a| a.active).sum::<i64>(),
        "plays24h": ranking.iter().map(|a| a.plays).sum::<i64>(),
        "watchHours24h": ranking.iter().map(|a| a.hours).sum::<f64>(),
        "pluginErrors24h": count_plugin_errors(&state.db, now - ChronoDuration::days(1)).await,
    });
    let public_ranking: Vec<Value> = ranking.into_iter().map(|activity| activity.json).collect();

    json_response(
        StatusCode::OK,
        &json!({
            "multiServerEnabled": true,
            "selectableServers": public_options,
            "selectedServerIds": selected,
            "scopeSource": scope_source,
            "servers": public_ranking,
            "inventory": inventory,
            "totals": totals,
        }),
    )
}

/// Loads every configured server and the size of its data.
async fn load_servers(db: &Database) -> Result<(Vec<ServerRow>, Vec<Value>), sqlx::Error> {
    let sql = r#"SELECT s."id",s."name",s."jellyfinServerId",s."url",CAST(s."updatedAt" AS TEXT),s."isActive",
                        (SELECT COUNT(*) FROM "Media" WHERE "serverId"=s."id"),
                        (SELECT COUNT(*) FROM "User" WHERE "serverId"=s."id"),
                        (SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=s."id"),
                        (SELECT COUNT(*) FROM "ActiveStream" WHERE "serverId"=s."id"),
                        CAST((SELECT COALESCE(SUM("durationWatched"),0)*1000 FROM "PlaybackHistory" WHERE "serverId"=s."id") AS BIGINT)
                 FROM "Server" s ORDER BY s."name""#;
    let rows: Vec<ServerCompareRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };
    Ok(rows
        .into_iter()
        .map(
            |(id, name, jf_id, url, updated, active, media, users, plays, streams, watched_ms)| {
                let inventory = json!({
                    "id": id,
                    "name": name,
                    "url": url,
                    "isActive": active,
                    "mediaCount": media,
                    "userCount": users,
                    "playsCount": plays,
                    "activeStreams": streams,
                    "totalWatchMs": watched_ms,
                });
                let server = ServerRow {
                    id,
                    name,
                    jf_id,
                    url,
                    updated,
                    active,
                };
                (server, inventory)
            },
        )
        .unzip())
}

/// Keeps the active servers (or all of them when none is active), once per address.
fn selectable_servers(servers: Vec<ServerRow>) -> Vec<ServerRow> {
    let has_active = servers.iter().any(|s| s.active);
    let mut preferred: HashMap<String, ServerRow> = HashMap::new();
    let mut options: Vec<ServerRow> = Vec::new();
    for server in servers {
        if has_active && !server.active {
            continue;
        }
        let address = server.url.trim().trim_end_matches('/').to_ascii_lowercase();
        if address.is_empty() {
            options.push(server);
        } else if preferred
            .get(&address)
            .is_none_or(|kept| server.rank() < kept.rank())
        {
            preferred.insert(address, server);
        }
    }
    options.extend(preferred.into_values());
    options.sort_by_key(|s| s.name.to_ascii_lowercase());
    options
}

/// Reads the comma-separated server selection from the query string, then the cookie.
fn requested_scope(headers: &HeaderMap, uri: &Uri) -> (String, &'static str) {
    let requested: Vec<String> = query_all(uri)
        .into_iter()
        .filter(|(key, _)| key == "servers")
        .map(|(_, value)| value)
        .collect();
    if !requested.is_empty() {
        return (requested.join(","), "query");
    }
    let Some(cookie) = extract_cookie(headers, "jellytrack_server_scope") else {
        return (String::new(), "none");
    };
    let decoded = url::form_urlencoded::parse(format!("v={cookie}").as_bytes())
        .next()
        .map_or(cookie, |(_, value)| value.into_owned());
    (decoded, "cookie")
}

async fn load_activity(
    db: &Database,
    server: &ServerRow,
    now: DateTime<Utc>,
) -> Result<ServerActivity, sqlx::Error> {
    let ((active, transcodes, stale, avg_raw), (plays, seconds)) = tokio::try_join!(
        load_stream_totals(db, Some(&server.id), now - ChronoDuration::minutes(5)),
        load_play_totals(db, &server.id, now - ChronoDuration::days(1)),
    )?;
    #[allow(clippy::cast_precision_loss)]
    let hours = (seconds as f64) / 3600.0;
    let gap = parse_time(&server.updated)
        .ok()
        .map(|updated| (now - updated).num_seconds().max(0));

    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let score = {
        let mut score = (plays as f64) * 0.15 + (active as f64) * 2.0
            - (transcodes as f64) * 1.5
            - (stale as f64) * 3.0;
        if gap.is_some_and(|seconds| seconds > 600) {
            score -= 5.0;
        }
        score.round() as i64
    };

    Ok(ServerActivity {
        active,
        plays,
        hours,
        score,
        json: json!({
            "id": server.id,
            "name": server.name,
            "activeStreams": active,
            "transcodes": transcodes,
            "staleStreams": stale,
            "avgBitrateKbps": avg_raw.map(average_kbps),
            "plays24h": plays,
            "watchHours24h": hours,
            "heartbeatGapSec": gap,
            "healthScore": score,
        }),
    })
}

/// Rounds an average bitrate to kbps; streams report bits per second or kbps.
pub(super) fn average_kbps(raw: f64) -> f64 {
    if raw >= 10_000.0 {
        (raw / 1000.0).round()
    } else {
        raw.round()
    }
}

/// Counts live, transcoding and stale streams of one server, or of all of them.
pub(super) async fn load_stream_totals(
    db: &Database,
    server_id: Option<&str>,
    stale_before: DateTime<Utc>,
) -> Result<StreamTotals, sqlx::Error> {
    let sql = admin_recovery_bind(
        r#"SELECT CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? THEN 1 ELSE 0 END),0) AS BIGINT),
                  CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? AND "playMethod"='Transcode' THEN 1 ELSE 0 END),0) AS BIGINT),
                  CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')<? THEN 1 ELSE 0 END),0) AS BIGINT),
                  AVG(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? AND "bitrate">0 THEN CAST("bitrate" AS DOUBLE PRECISION) END)
           FROM "ActiveStream" WHERE "serverId"=COALESCE(?,"serverId")"#,
        db.driver(),
    );
    match db {
        Database::Sqlite(pool) => {
            let bound = stale_before.format(SPACED_TIME).to_string();
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(&bound)
                .bind(&bound)
                .bind(&bound)
                .bind(&bound)
                .bind(server_id)
                .fetch_one(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(stale_before)
                .bind(stale_before)
                .bind(stale_before)
                .bind(stale_before)
                .bind(server_id)
                .fetch_one(pool)
                .await
        }
    }
}

async fn load_play_totals(
    db: &Database,
    server_id: &str,
    since: DateTime<Utc>,
) -> Result<(i64, i64), sqlx::Error> {
    let sql = db.bind(
        r#"SELECT COUNT(*), CAST(COALESCE(SUM("durationWatched"),0) AS BIGINT)
           FROM "PlaybackHistory" WHERE "serverId"=? AND "startedAt">=?"#,
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(format_utc(since))
                .fetch_one(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(since)
                .fetch_one(pool)
                .await
        }
    }
}

async fn count_plugin_errors(db: &Database, since: DateTime<Utc>) -> i64 {
    let sql = admin_recovery_bind(
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE REPLACE("createdAt",'T',' ')>=? AND "action" IN ('plugin.events.unauthorized','plugin.events.rate_limited','plugin.events.payload_too_large','plugin.events.invalid_payload','plugin.events.invalid_content_type')"#,
        db.driver(),
    );
    let count = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(since.format(SPACED_TIME).to_string())
                .fetch_one(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(since)
                .fetch_one(pool)
                .await
        }
    };
    count.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_entry_is_kept_per_active_address() {
        let server = |id: &str, jf_id: &str, url: &str, active: bool| ServerRow {
            id: id.to_owned(),
            name: id.to_owned(),
            jf_id: jf_id.to_owned(),
            url: url.to_owned(),
            updated: String::new(),
            active,
        };
        let options = selectable_servers(vec![
            server("a", "", "http://one/", true),
            server("b", "jf", "http://ONE", true),
            server("c", "jf2", "http://two", true),
            server("d", "jf3", "http://three", false),
        ]);
        let ids: Vec<&str> = options.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["b", "c"]);
    }
}
