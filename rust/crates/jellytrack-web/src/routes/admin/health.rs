//! Admin health dashboard, plugin health diagnostics/probe, and multi-server
//! comparison endpoints.
//!
//! Mirrors Go's `adminHealth`, `healthSummary`, `recoveredSecurityAlerts`,
//! `adminPluginHealth`, `pluginSummary`, and `recoveredServerCompare`.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::COOKIE;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use jellytrack_auth::{Principal, extract_cookie};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, list_text, parse_time};
use jellytrack_plugin::{PluginRequest, normalize_telemetry};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::audit::record_audit;
use crate::multiserver::server_connection_info;
use crate::responses::{json_error, json_response, parse_string_list, query_all};
use crate::routes::admin::security::resolve_plugin_timeout;
use crate::state::AppState;

const MAX_PROBE_BODY: usize = 4_096;

type HealthStateRow = (Option<String>, Option<String>, Option<String>);
type OrphanPlaybackRow = (String, String, i64, String, String, String);
type HealthEventRow = (String, String, String, String);
type RecentHealthEventRow = (String, String, String, String, String, String);
type SharingAlertRow = (String, String, String, String);
type CorruptAlertRow = (String, String, i64, String);
type PluginStreamAgg = (i64, i64, i64, Option<f64>);
type PluginSummaryRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);
type ServerCompareRow = (String, String, String, String, String, bool);

struct SharedAlertInfo {
    name: String,
    date: String,
    ips: Vec<String>,
}

/// Adapts SQLite `REPLACE(col, 'T', ' ')` timestamp comparison to native
/// PostgreSQL timestamp columns when running on PostgreSQL.
fn admin_recovery_bind(query: &str, driver: DatabaseDriver) -> String {
    let adjusted = if driver == DatabaseDriver::Postgres {
        let mut s = query.to_owned();
        for col in [
            r#""createdAt""#,
            r#""startedAt""#,
            r#"p."startedAt""#,
            r#""lastPingAt""#,
        ] {
            s = s.replace(&format!("REPLACE({col},'T',' ')"), col);
        }
        s
    } else {
        query.to_owned()
    };
    jellytrack_db::bind_query(&adjusted, driver)
}

/// `GET /api/admin/health`
#[allow(clippy::too_many_lines)]
pub async fn admin_health(State(state): State<AppState>) -> Response {
    let Ok(mut result) = health_summary(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot read server health",
        );
    };

    let Ok(orphans) = fetch_orphan_playbacks(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les lectures orphelines.",
        );
    };

    let Ok(timeline) = build_anomaly_timeline(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les événements système.",
        );
    };

    let Ok(events) = fetch_recent_health_events(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les événements récents.",
        );
    };

    let Ok(alerts) = fetch_security_alerts(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les anomalies de sécurité.",
        );
    };

    result.insert("orphanPlaybacks".to_owned(), Value::Array(orphans));
    result.insert("recentEvents".to_owned(), Value::Array(events));
    result.insert("anomalyTimeline".to_owned(), Value::Array(timeline));
    result.insert("securityAlerts".to_owned(), Value::Array(alerts));

    json_response(StatusCode::OK, &Value::Object(result))
}

async fn health_summary(db: &Database) -> Result<Map<String, Value>, String> {
    let db_status = if db.ping().await.is_ok() {
        "healthy"
    } else {
        "unreachable"
    };

    let active_streams: i64 = query_scalar_i64(db, r#"SELECT COUNT(*) FROM "ActiveStream""#).await;
    let orphan_sql = r#"SELECT COUNT(*) FROM "PlaybackHistory" p
                        WHERE p."endedAt" IS NULL
                          AND NOT EXISTS(
                              SELECT 1 FROM "ActiveStream" a
                              WHERE a."serverId"=p."serverId"
                                AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND a."userId"=p."userId" AND a."mediaId"=p."mediaId"))
                          )"#;
    let open_orphans: i64 = query_scalar_i64(db, orphan_sql).await;

    let state_sql = r#"SELECT CAST("monitor" AS TEXT), CAST("sync" AS TEXT), CAST("backup" AS TEXT) FROM "SystemHealthState" WHERE "id"='global'"#;
    let state_row: Option<HealthStateRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(state_sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(state_sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };

    let (mon_raw, sync_raw, backup_raw) = state_row.unwrap_or((None, None, None));
    let monitor_state = parse_json_or(
        mon_raw.as_deref(),
        json!({ "status": "idle", "lastPollAt": null }),
    );
    let sync_state = parse_json_or(sync_raw.as_deref(), json!({ "status": "ok" }));
    let backup_state = parse_json_or(backup_raw.as_deref(), json!({ "status": "ok" }));

    let excl_sql = format!(
        r#"SELECT {} FROM "GlobalSettings" WHERE "id"='global'"#,
        list_text(db.driver(), r#""excludedLibraries""#)
    );
    let excl_raw: String = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(&excl_sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_scalar(&excl_sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
    };

    let connections = server_connection_info(db)
        .await
        .map_err(|e| e.to_string())?;

    let mut out = Map::new();
    out.insert(
        "status".to_owned(),
        json!({
            "monitor": monitor_state,
            "sync": sync_state,
            "backup": backup_state,
        }),
    );
    out.insert(
        "servers".to_owned(),
        serde_json::to_value(&connections).unwrap_or_else(|_| Value::Array(Vec::new())),
    );
    out.insert("database".to_owned(), Value::String(db_status.to_owned()));
    out.insert(
        "driver".to_owned(),
        Value::String(db.driver().as_str().to_owned()),
    );
    out.insert(
        "timestamp".to_owned(),
        Value::String(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)),
    );
    out.insert("isValkeyEnabled".to_owned(), Value::Bool(false));
    out.insert(
        "excludedLibraries".to_owned(),
        json!(parse_string_list(&excl_raw)),
    );
    out.insert(
        "counts".to_owned(),
        json!({
            "activeStreams": active_streams,
            "openPlaybackOrphans": open_orphans,
            "dbStreamsWithoutValkey": 0,
            "valkeyOrphans": 0,
        }),
    );
    Ok(out)
}

async fn fetch_orphan_playbacks(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let sql = r#"SELECT p."id", CAST(p."startedAt" AS TEXT), CAST(COALESCE(p."durationWatched",0) AS BIGINT),
                        COALESCE(u."username",'Utilisateur Supprimé'),
                        COALESCE(m."title",'Média inconnu'),
                        COALESCE(m."collectionType",m."type",'?')
                 FROM "PlaybackHistory" p
                 LEFT JOIN "User" u ON u."id"=p."userId"
                 LEFT JOIN "Media" m ON m."id"=p."mediaId"
                 WHERE p."endedAt" IS NULL
                   AND NOT EXISTS(
                       SELECT 1 FROM "ActiveStream" a
                       WHERE a."serverId"=p."serverId"
                         AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND a."userId"=p."userId" AND a."mediaId"=p."mediaId"))
                   )
                 ORDER BY p."startedAt" DESC
                 LIMIT 20"#;

    let rows: Vec<OrphanPlaybackRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(|(id, started, duration, user, title, library)| {
            json!({
                "id": id,
                "startedAt": started,
                "durationWatched": duration,
                "username": user,
                "mediaTitle": title,
                "library": library,
            })
        })
        .collect())
}

async fn build_anomaly_timeline(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let today = Utc::now().date_naive();
    let start_date = today - ChronoDuration::days(13);
    let Some(start_naive) = start_date.and_hms_opt(0, 0, 0) else {
        return Ok(Vec::new());
    };
    let start_dt = DateTime::<Utc>::from_naive_utc_and_offset(start_naive, Utc);
    let start_str = start_dt.format("%Y-%m-%d %H:%M:%S").to_string();

    let mut day_keys: Vec<(String, String)> = Vec::with_capacity(14);
    let mut counters: HashMap<String, [i64; 4]> = HashMap::with_capacity(14);
    for i in 0..14 {
        let day = start_date + ChronoDuration::days(i);
        let iso = day.format("%Y-%m-%d").to_string();
        let label = day.format("%d/%m").to_string();
        counters.insert(iso.clone(), [0, 0, 0, 0]);
        day_keys.push((iso, label));
    }

    let sql = admin_recovery_bind(
        r#"SELECT "source", "kind", COALESCE(CAST("details" AS TEXT),'{}'), CAST("createdAt" AS TEXT)
           FROM "SystemHealthEvent"
           WHERE REPLACE("createdAt",'T',' ') >= ?
           ORDER BY "createdAt" DESC"#,
        db.driver(),
    );
    let rows: Vec<HealthEventRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&sql)
                .bind(&start_str)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => sqlx::query_as(&sql).bind(start_dt).fetch_all(pool).await?,
    };

    for (source, kind, detail, created) in rows {
        let Ok(ts) = parse_time(&created) else {
            continue;
        };
        let key_day = ts.format("%Y-%m-%d").to_string();
        let Some(slot) = counters.get_mut(&key_day) else {
            continue;
        };

        let details: Value = serde_json::from_str(&detail).unwrap_or(Value::Null);
        let count = details
            .get("count")
            .and_then(Value::as_i64)
            .filter(|&n| n > 0)
            .unwrap_or(1);

        let kind_lower = kind.to_ascii_lowercase();
        let is_cleanup = [
            "ghost",
            "orphan",
            "open-playback",
            "cleanup",
            "clean",
            "prune",
            "purge",
        ]
        .iter()
        .any(|needle| kind_lower.contains(needle));

        if is_cleanup {
            slot[3] += count;
        } else if kind_lower.contains("error") {
            match source.as_str() {
                "monitor" => slot[0] += count,
                "sync" => slot[1] += count,
                "backup" => slot[2] += count,
                _ => {}
            }
        }
    }

    let timeline = day_keys
        .into_iter()
        .map(|(iso, label)| {
            let [mon, sync, bkp, clean] = counters.get(&iso).copied().unwrap_or([0; 4]);
            json!({
                "day": label,
                "monitorErrors": mon,
                "syncErrors": sync,
                "backupErrors": bkp,
                "cleanupOps": clean,
            })
        })
        .collect();
    Ok(timeline)
}

async fn fetch_recent_health_events(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let sql = r#"SELECT "id", "source", "kind", "message", COALESCE(CAST("details" AS TEXT),'{}'), CAST("createdAt" AS TEXT)
                 FROM "SystemHealthEvent"
                 ORDER BY "createdAt" DESC
                 LIMIT 20"#;
    let rows: Vec<RecentHealthEventRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(|(id, source, kind, message, raw_details, created_at)| {
            let details: Value = serde_json::from_str(&raw_details).unwrap_or(Value::Null);
            json!({
                "id": id,
                "source": source,
                "kind": kind,
                "message": message,
                "details": details,
                "createdAt": created_at,
            })
        })
        .collect())
}

#[allow(clippy::too_many_lines)]
async fn fetch_security_alerts(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let mut alerts = Vec::new();
    let day_dt = Utc::now() - ChronoDuration::days(1);
    let day_str = day_dt.format("%Y-%m-%d %H:%M:%S").to_string();

    let sharing_sql = admin_recovery_bind(
        r#"SELECT p."userId", COALESCE(u."username",'Utilisateur'), p."ipAddress", CAST(p."startedAt" AS TEXT)
           FROM "PlaybackHistory" p
           LEFT JOIN "User" u ON u."id"=p."userId"
           WHERE REPLACE(p."startedAt",'T',' ') >= ?
             AND p."userId" IS NOT NULL
             AND p."ipAddress" IS NOT NULL
             AND p."ipAddress" <> ''
           ORDER BY p."startedAt" DESC"#,
        db.driver(),
    );

    let sharing_rows: Vec<SharingAlertRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&sharing_sql)
                .bind(&day_str)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&sharing_sql)
                .bind(day_dt)
                .fetch_all(pool)
                .await?
        }
    };

    let mut users: HashMap<String, SharedAlertInfo> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for (id, name, ip, date) in sharing_rows {
        let entry = users.entry(id.clone()).or_insert_with(|| {
            order.push(id);
            SharedAlertInfo {
                name,
                date,
                ips: Vec::new(),
            }
        });
        if !entry.ips.contains(&ip) {
            entry.ips.push(ip);
        }
    }

    for id in order {
        if let Some(info) = users.get(&id)
            && info.ips.len() > 1
        {
            let shown = &info.ips[..info.ips.len().min(3)];
            alerts.push(json!({
                "id": format!("sharing_{id}"),
                "type": "account_sharing",
                "severity": "warning",
                "title": format!("Double localisation : {}", info.name),
                "description": format!(
                    "Utilisé depuis {} adresses IP distinctes ({}) au cours des 24 dernières heures.",
                    info.ips.len(),
                    shown.join(", ")
                ),
                "timestamp": info.date,
                "metadata": {
                    "username": info.name,
                    "ipCount": info.ips.len(),
                },
            }));
        }
    }

    let week_dt = Utc::now() - ChronoDuration::days(7);
    let week_str = week_dt.format("%Y-%m-%d %H:%M:%S").to_string();
    let corrupt_sql = admin_recovery_bind(
        r#"SELECT p."mediaId", COALESCE(m."title",'Média inconnu'), CAST(COUNT(DISTINCT p."userId") AS BIGINT), CAST(MAX(p."startedAt") AS TEXT)
           FROM "PlaybackHistory" p
           LEFT JOIN "Media" m ON m."id"=p."mediaId"
           WHERE REPLACE(p."startedAt",'T',' ') >= ?
             AND p."durationWatched" <= 15
             AND p."userId" IS NOT NULL
             AND p."mediaId" <> ''
           GROUP BY p."mediaId", m."title"
           HAVING COUNT(DISTINCT p."userId") >= 3"#,
        db.driver(),
    );
    let corrupt_rows: Vec<CorruptAlertRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&corrupt_sql)
                .bind(&week_str)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&corrupt_sql)
                .bind(week_dt)
                .fetch_all(pool)
                .await?
        }
    };

    for (id, title, count, date) in corrupt_rows {
        alerts.push(json!({
            "id": format!("corrupt_{id}"),
            "type": "corrupted_media",
            "severity": "critical",
            "title": format!("Fichier potentiellement corrompu : {title}"),
            "description": format!(
                "Fermé après moins de 15s par {count} spectateurs différents. Vérifiez l'encodage du fichier."
            ),
            "timestamp": date,
            "metadata": {
                "title": title,
                "userCount": count,
            },
        }));
    }

    alerts.truncate(10);
    Ok(alerts)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginHealthActionBody {
    #[serde(default)]
    action: String,
    #[serde(default, alias = "apiKey", alias = "APIKey")]
    api_key: String,
}

/// `POST /api/admin/plugin/health` — runs `test_connection` or `force_heartbeat`
/// directly against `state.plugin`.
pub async fn post_plugin_health(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_PROBE_BODY {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let mut de = serde_json::Deserializer::from_slice(&body);
    let Ok(parsed) = PluginHealthActionBody::deserialize(&mut de) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };
    if de.end().is_err() {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }

    if parsed.action != "test_connection" && parsed.action != "force_heartbeat" {
        return json_error(StatusCode::BAD_REQUEST, "Action non supportée.");
    }

    let mut req = PluginRequest {
        method: "GET".to_owned(),
        content_type: None,
        ..PluginRequest::default()
    };

    if parsed.action == "force_heartbeat" {
        let key = parsed.api_key.trim();
        if key.is_empty() {
            return json_error(StatusCode::BAD_REQUEST, "Clé API requise.");
        }
        let srv_sql = r#"SELECT "jellyfinServerId","name","url" FROM "Server" WHERE "isActive"=TRUE ORDER BY "createdAt" LIMIT 1"#;
        let srv: Option<(String, String, String)> = match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(srv_sql)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(srv_sql)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        let Some((jf_id, name, server_url)) = srv else {
            return json_error(StatusCode::BAD_REQUEST, "Serveur Jellyfin actif requis.");
        };

        let payload = serde_json::to_vec(&json!({
            "event": "Heartbeat",
            "eventSchemaVersion": 3,
            "pluginVersion": "manual-probe",
            "serverId": jf_id,
            "serverName": name,
            "serverUrl": server_url,
            "users": [],
        }))
        .unwrap_or_default();

        "POST".clone_into(&mut req.method);
        req.content_type = Some("application/json".to_owned());
        req.authorization = Some(format!("Bearer {key}"));
        req.content_length = Some(payload.len());
        req.body = payload;
    }

    let started = Instant::now();
    let plugin_resp = state.plugin.handle_request(req).await;
    let elapsed_ms = started.elapsed().as_millis();

    let mut ok = (200..300).contains(&plugin_resp.status);
    if let Some(ref body_val) = plugin_resp.body
        && (body_val.get("ok") == Some(&Value::Bool(false))
            || body_val.get("success") == Some(&Value::Bool(false)))
    {
        ok = false;
    }

    let audit_details = json!({ "ok": ok, "status": plugin_resp.status });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        &format!("admin.plugin.health.{}", parsed.action),
        None,
        Some(&audit_details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "ok": ok,
            "status": plugin_resp.status,
            "latencyMs": elapsed_ms,
            "response": plugin_resp.body,
        }),
    )
}

/// `GET /api/admin/plugin/health`
#[allow(clippy::too_many_lines)]
pub async fn get_plugin_health(State(state): State<AppState>) -> Response {
    let (mut plugin_map, gap_sec) = plugin_summary(&state.db).await;

    let day_dt = Utc::now() - ChronoDuration::days(1);
    let day_str = day_dt.format("%Y-%m-%d %H:%M:%S").to_string();

    let ping_sql = admin_recovery_bind(
        r#"SELECT CAST("createdAt" AS TEXT), COALESCE(CAST("details" AS TEXT),'{}')
           FROM "SystemHealthEvent"
           WHERE "kind"='monitor_ping' AND REPLACE("createdAt",'T',' ') >= ?
           ORDER BY "createdAt""#,
        state.driver(),
    );
    let ping_rows: Vec<(String, String)> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(&ping_sql)
            .bind(&day_str)
            .fetch_all(pool)
            .await
        {
            Ok(rows) => rows,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les heartbeats.",
                );
            }
        },
        Database::Postgres(pool) => {
            match sqlx::query_as(&ping_sql).bind(day_dt).fetch_all(pool).await {
                Ok(rows) => rows,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les heartbeats.",
                    );
                }
            }
        }
    };

    let mut series: Vec<Map<String, Value>> = Vec::new();
    let mut intervals: Vec<f64> = Vec::new();
    let mut previous: Option<DateTime<Utc>> = None;
    let mut last_details: Option<Map<String, Value>> = None;
    let count = ping_rows.len();

    for (created, raw) in ping_rows {
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) {
            last_details = Some(obj);
        }
        let parsed = parse_time(&created).ok();
        if let (Some(prev), Some(curr)) = (previous, parsed) {
            #[allow(clippy::cast_precision_loss)]
            let sec = (curr - prev).num_milliseconds() as f64 / 1000.0;
            intervals.push(sec);
            let mut point = Map::new();
            point.insert("timestamp".to_owned(), Value::String(created));
            point.insert("intervalSec".to_owned(), json!(sec));
            series.push(point);
        }
        if parsed.is_some() {
            previous = parsed;
        }
    }

    let p50 = percentile(&intervals, 0.50);
    let mut jitters = Vec::with_capacity(intervals.len());
    if let Some(median) = p50 {
        for (idx, sec) in intervals.iter().enumerate() {
            let jitter = (sec - median).abs();
            jitters.push(jitter);
            if let Some(point) = series.get_mut(idx) {
                point.insert("jitterSec".to_owned(), json!(jitter));
            }
        }
    }

    let sampled_series: Vec<Value> = if series.len() > 240 {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let step = ((series.len() as f64) / 240.0).ceil().max(1.0) as usize;
        let last_idx = series.len() - 1;
        series
            .into_iter()
            .enumerate()
            .filter(|(i, _)| i % step == 0 || *i == last_idx)
            .map(|(_, m)| Value::Object(m))
            .collect()
    } else {
        series.into_iter().map(Value::Object).collect()
    };

    let timeout = resolve_plugin_timeout(&state.db).await.as_secs_f64();
    let gap_warning = positive_env("PLUGIN_HEALTH_GAP_WARNING_SEC", timeout.round().max(60.0));
    let gap_critical = positive_env(
        "PLUGIN_HEALTH_GAP_CRITICAL_SEC",
        (timeout * 1.5).round().max(gap_warning + 1.0),
    )
    .max(gap_warning + 1.0);
    let jitter_warning = positive_env(
        "PLUGIN_HEALTH_JITTER_WARNING_SEC",
        (timeout * 0.3).round().max(30.0),
    );
    let jitter_critical = positive_env(
        "PLUGIN_HEALTH_JITTER_CRITICAL_SEC",
        (timeout * 0.5).round().max(jitter_warning + 1.0),
    )
    .max(jitter_warning + 0.1);

    let healthy = gap_sec.is_some_and(|gap| gap >= 0.0 && gap <= timeout);
    plugin_map.insert("connected".to_owned(), Value::Bool(healthy));
    plugin_map.insert(
        "jellyfinVersion".to_owned(),
        last_details
            .as_ref()
            .and_then(|d| d.get("jellyfinVersion"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    plugin_map.insert(
        "schemaVersion".to_owned(),
        last_details
            .as_ref()
            .and_then(|d| d.get("eventSchemaVersion"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    plugin_map.insert(
        "transport".to_owned(),
        last_details
            .as_ref()
            .and_then(|d| d.get("transport"))
            .cloned()
            .unwrap_or(Value::Null),
    );

    let reported = json!({
        "queueDepth": last_details.as_ref().and_then(|d| d.get("queueDepth")).cloned().unwrap_or(Value::Null),
        "retries": last_details.as_ref().and_then(|d| d.get("retries")).cloned().unwrap_or(Value::Null),
        "lastHttpCode": last_details.as_ref().and_then(|d| d.get("lastHttpCode")).cloned().unwrap_or(Value::Null),
        "coalescedProgressEvents": last_details.as_ref().and_then(|d| d.get("coalescedProgressEvents")).cloned().unwrap_or(Value::Null),
        "note": "Metrics are reported by the plugin when available.",
    });

    let fail_sql = admin_recovery_bind(
        r#"SELECT "action", COALESCE("ipAddress",''), CAST("createdAt" AS TEXT)
           FROM "AdminAuditLog"
           WHERE REPLACE("createdAt",'T',' ') >= ?
             AND "action" IN ('plugin.events.unauthorized','plugin.events.rate_limited','plugin.events.payload_too_large','plugin.events.invalid_payload','plugin.events.invalid_content_type')
           ORDER BY "createdAt" DESC"#,
        state.driver(),
    );
    let fail_rows: Vec<(String, String, String)> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(&fail_sql)
            .bind(&day_str)
            .fetch_all(pool)
            .await
        {
            Ok(rows) => rows,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les erreurs plugin.",
                );
            }
        },
        Database::Postgres(pool) => {
            match sqlx::query_as(&fail_sql).bind(day_dt).fetch_all(pool).await {
                Ok(rows) => rows,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les erreurs plugin.",
                    );
                }
            }
        }
    };

    let mut failure_counts: HashMap<String, i64> = HashMap::new();
    let mut recent_failures: Vec<Value> = Vec::new();
    for (action, ip, created) in fail_rows {
        *failure_counts.entry(action.clone()).or_insert(0) += 1;
        if recent_failures.len() < 20 {
            recent_failures.push(json!({
                "action": action,
                "ipAddress": ip,
                "createdAt": created,
            }));
        }
    }
    let total_failures: i64 = failure_counts.values().sum();

    let mon_err_sql = admin_recovery_bind(
        r#"SELECT COUNT(*) FROM "SystemHealthEvent" WHERE "source"='monitor' AND "kind" LIKE '%error%' AND REPLACE("createdAt",'T',' ') >= ?"#,
        state.driver(),
    );
    let monitor_errors: i64 = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(&mon_err_sql)
            .bind(&day_str)
            .fetch_one(pool)
            .await
            .unwrap_or(0),
        Database::Postgres(pool) => sqlx::query_scalar(&mon_err_sql)
            .bind(day_dt)
            .fetch_one(pool)
            .await
            .unwrap_or(0),
    };

    #[allow(clippy::cast_possible_truncation)]
    let threshold_dt = Utc::now() - ChronoDuration::seconds(timeout as i64);
    let threshold_str = threshold_dt.format("%Y-%m-%d %H:%M:%S").to_string();
    let stream_sql = admin_recovery_bind(
        r#"SELECT CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? THEN 1 ELSE 0 END),0) AS BIGINT),
                  CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? AND "playMethod"='Transcode' THEN 1 ELSE 0 END),0) AS BIGINT),
                  CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')<? THEN 1 ELSE 0 END),0) AS BIGINT),
                  AVG(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? AND "bitrate">0 THEN CAST("bitrate" AS DOUBLE PRECISION) END)
           FROM "ActiveStream""#,
        state.driver(),
    );
    let stream_agg: PluginStreamAgg = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(&stream_sql)
            .bind(&threshold_str)
            .bind(&threshold_str)
            .bind(&threshold_str)
            .bind(&threshold_str)
            .fetch_one(pool)
            .await
        {
            Ok(v) => v,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les flux plugin.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query_as(&stream_sql)
            .bind(threshold_dt)
            .bind(threshold_dt)
            .bind(threshold_dt)
            .bind(threshold_dt)
            .fetch_one(pool)
            .await
        {
            Ok(v) => v,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les flux plugin.",
                );
            }
        },
    };

    let avg_bitrate = stream_agg.3.map(|mut v| {
        if v >= 10_000.0 {
            v /= 1000.0;
        }
        v.round()
    });

    let tel_sql = r#"SELECT CAST("pluginTelemetrySettings" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let tel_raw: Option<Option<String>> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(tel_sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(tel_sql).fetch_optional(pool).await.ok(),
    };
    let tel_parsed = tel_raw
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let telemetry_settings = normalize_telemetry(tel_parsed.as_ref().and_then(Value::as_object));

    json_response(
        StatusCode::OK,
        &json!({
            "healthy": healthy,
            "lastSeen": plugin_map.get("lastSeen").cloned().unwrap_or(Value::Null),
            "version": plugin_map.get("version").cloned().unwrap_or(Value::Null),
            "plugin": Value::Object(plugin_map),
            "heartbeat": {
                "gapSec": gap_sec,
                "count24h": count,
                "intervalP50Sec": p50,
                "intervalP95Sec": percentile(&intervals, 0.95),
                "jitterP95Sec": percentile(&jitters, 0.95),
                "intervalSeries24h": sampled_series,
            },
            "thresholdDefaults": {
                "gapWarningSec": gap_warning,
                "gapCriticalSec": gap_critical,
                "jitterWarningSec": jitter_warning,
                "jitterCriticalSec": jitter_critical,
            },
            "pluginReportedMetrics": reported,
            "ingestion": {
                "successEstimate24h": count,
                "failureCount24h": total_failures,
                "unauthorized24h": failure_counts.get("plugin.events.unauthorized").copied().unwrap_or(0),
                "rateLimited24h": failure_counts.get("plugin.events.rate_limited").copied().unwrap_or(0),
                "invalidPayload24h": failure_counts.get("plugin.events.invalid_payload").copied().unwrap_or(0),
                "monitorErrors24h": monitor_errors,
                "successRate24h": Value::Null,
                "observabilityNote": "Not all plugin requests have persisted ingestion counters; success rate unavailable.",
            },
            "recentFailures": recent_failures,
            "streams": {
                "active": stream_agg.0,
                "transcodes": stream_agg.1,
                "stale": stream_agg.2,
                "avgBitrateKbps": avg_bitrate,
            },
            "generatedAt": jellytrack_db::format_utc(Utc::now()),
            "telemetrySettings": telemetry_settings,
        }),
    )
}

async fn plugin_summary(db: &Database) -> (Map<String, Value>, Option<f64>) {
    let sql = r#"SELECT CAST("pluginLastSeen" AS TEXT), "pluginVersion", "pluginServerName", "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#;
    let row: Option<PluginSummaryRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let (last_seen, version, server, api_key) = row.unwrap_or((None, None, None, None));
    let clean = |o: Option<String>| o.filter(|s| !s.is_empty());
    let last_seen_clean = clean(last_seen);

    let gap_sec = last_seen_clean
        .as_deref()
        .and_then(|s| parse_time(s).ok())
        .map(|ts| {
            #[allow(clippy::cast_precision_loss)]
            let secs = (Utc::now() - ts).num_milliseconds() as f64 / 1000.0;
            secs.round()
        });

    let mut map = Map::new();
    map.insert("connected".to_owned(), Value::Bool(false));
    map.insert(
        "lastSeen".to_owned(),
        last_seen_clean.map_or(Value::Null, Value::String),
    );
    map.insert(
        "version".to_owned(),
        clean(version).map_or(Value::Null, Value::String),
    );
    map.insert(
        "serverName".to_owned(),
        clean(server).map_or(Value::Null, Value::String),
    );
    map.insert(
        "hasApiKey".to_owned(),
        Value::Bool(api_key.as_deref().is_some_and(|k| !k.is_empty())),
    );
    map.insert(
        "endpoint".to_owned(),
        Value::String("/api/plugin/events".to_owned()),
    );
    (map, gap_sec)
}

#[derive(Clone)]
struct ServerRow {
    id: String,
    name: String,
    jf_id: String,
    url: String,
    updated: String,
    active: bool,
}

/// `GET /api/admin/server-compare`
#[allow(clippy::too_many_lines)]
pub async fn server_compare(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let sql = r#"SELECT "id","name","jellyfinServerId","url",CAST("updatedAt" AS TEXT),"isActive" FROM "Server" ORDER BY "name""#;
    let raw_rows: Vec<ServerCompareRow> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les serveurs.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query_as(sql).fetch_all(pool).await {
            Ok(r) => r,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les serveurs.",
                );
            }
        },
    };

    let mut servers = Vec::with_capacity(raw_rows.len());
    let mut has_active = false;
    for (id, name, jf_id, url, updated, active) in raw_rows {
        has_active = has_active || active;
        servers.push(ServerRow {
            id,
            name,
            jf_id,
            url,
            updated,
            active,
        });
    }

    let inv_sql = state.db.bind(
        r#"SELECT (SELECT COUNT(*) FROM "Media" WHERE "serverId"=?),
                  (SELECT COUNT(*) FROM "User" WHERE "serverId"=?),
                  (SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=?),
                  (SELECT COUNT(*) FROM "ActiveStream" WHERE "serverId"=?),
                  CAST((SELECT COALESCE(SUM("durationWatched"),0)*1000 FROM "PlaybackHistory" WHERE "serverId"=?) AS BIGINT)"#,
    );
    let mut inventory = Vec::with_capacity(servers.len());
    for srv in &servers {
        let counts: (i64, i64, i64, i64, i64) = match &state.db {
            Database::Sqlite(pool) => match sqlx::query_as(&inv_sql)
                .bind(&srv.id)
                .bind(&srv.id)
                .bind(&srv.id)
                .bind(&srv.id)
                .bind(&srv.id)
                .fetch_one(pool)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire l’inventaire.",
                    );
                }
            },
            Database::Postgres(pool) => match sqlx::query_as(&inv_sql)
                .bind(&srv.id)
                .bind(&srv.id)
                .bind(&srv.id)
                .bind(&srv.id)
                .bind(&srv.id)
                .fetch_one(pool)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire l’inventaire.",
                    );
                }
            },
        };
        inventory.push(json!({
            "id": srv.id,
            "name": srv.name,
            "url": srv.url,
            "isActive": srv.active,
            "mediaCount": counts.0,
            "userCount": counts.1,
            "playsCount": counts.2,
            "activeStreams": counts.3,
            "totalWatchMs": counts.4,
        }));
    }

    let priority = |s: &ServerRow| -> i32 {
        let j = s.jf_id.trim().to_ascii_lowercase();
        if j == "master" {
            -10
        } else if j.is_empty() {
            5
        } else {
            0
        }
    };

    let mut preferred: HashMap<String, ServerRow> = HashMap::new();
    let mut options: Vec<ServerRow> = Vec::new();
    for s in &servers {
        if has_active && !s.active {
            continue;
        }
        let key = s.url.trim().trim_end_matches('/').to_ascii_lowercase();
        if key.is_empty() {
            options.push(s.clone());
            continue;
        }
        let replace = match preferred.get(&key) {
            None => true,
            Some(old) => {
                priority(s) < priority(old)
                    || (priority(s) == priority(old)
                        && s.name.to_ascii_lowercase() < old.name.to_ascii_lowercase())
            }
        };
        if replace {
            preferred.insert(key, s.clone());
        }
    }
    options.extend(preferred.into_values());
    options.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });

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

    let requested_servers: Vec<String> = query_all(&uri)
        .into_iter()
        .filter(|(k, _)| k == "servers")
        .map(|(_, v)| v)
        .collect();
    let (raw_scope, scope_source) = if !requested_servers.is_empty() {
        (requested_servers.join(","), "query")
    } else if let Some(cookie_val) = headers
        .get(COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|_| extract_cookie(&headers, "jellytrack_server_scope"))
    {
        let decoded = url::form_urlencoded::parse(format!("v={cookie_val}").as_bytes())
            .next()
            .map_or(cookie_val, |(_, v)| v.into_owned());
        (decoded, "cookie")
    } else {
        (String::new(), "none")
    };

    let valid_ids: HashSet<&str> = options.iter().map(|s| s.id.as_str()).collect();
    let mut selected: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for piece in raw_scope.split(',') {
        let id = piece.trim();
        if valid_ids.contains(id) && seen.insert(id.to_owned()) {
            selected.push(id.to_owned());
        }
    }

    let now = Utc::now();
    let stale_dt = now - ChronoDuration::minutes(5);
    let stale_str = stale_dt.format("%Y-%m-%d %H:%M:%S").to_string();
    let day_dt = now - ChronoDuration::days(1);
    let day_str = day_dt.format("%Y-%m-%d %H:%M:%S").to_string();

    let stream_sql = admin_recovery_bind(
        r#"SELECT CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? THEN 1 ELSE 0 END),0) AS BIGINT),
                  CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? AND "playMethod"='Transcode' THEN 1 ELSE 0 END),0) AS BIGINT),
                  CAST(COALESCE(SUM(CASE WHEN REPLACE("lastPingAt",'T',' ')<? THEN 1 ELSE 0 END),0) AS BIGINT),
                  AVG(CASE WHEN REPLACE("lastPingAt",'T',' ')>=? AND "bitrate">0 THEN CAST("bitrate" AS DOUBLE PRECISION) END)
           FROM "ActiveStream" WHERE "serverId"=?"#,
        state.driver(),
    );
    let play_sql = admin_recovery_bind(
        r#"SELECT COUNT(*), CAST(COALESCE(SUM("durationWatched"),0) AS BIGINT)
           FROM "PlaybackHistory" WHERE "serverId"=? AND REPLACE("startedAt",'T',' ')>=?"#,
        state.driver(),
    );

    let mut ranking: Vec<(i64, Value)> = Vec::new();
    let mut total_active: i64 = 0;
    let mut total_plays: i64 = 0;
    let mut total_hours: f64 = 0.0;

    for s in &options {
        if !selected.is_empty() && !seen.contains(&s.id) {
            continue;
        }
        let (active_s, transcodes, stale_s, avg_raw): (i64, i64, i64, Option<f64>) = match &state.db
        {
            Database::Sqlite(pool) => match sqlx::query_as(&stream_sql)
                .bind(&stale_str)
                .bind(&stale_str)
                .bind(&stale_str)
                .bind(&stale_str)
                .bind(&s.id)
                .fetch_one(pool)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les flux.",
                    );
                }
            },
            Database::Postgres(pool) => match sqlx::query_as(&stream_sql)
                .bind(stale_dt)
                .bind(stale_dt)
                .bind(stale_dt)
                .bind(stale_dt)
                .bind(&s.id)
                .fetch_one(pool)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les flux.",
                    );
                }
            },
        };

        let avg_bitrate = avg_raw.map(|mut v| {
            if v >= 10_000.0 {
                v /= 1000.0;
            }
            v.round()
        });

        let (plays, seconds): (i64, i64) = match &state.db {
            Database::Sqlite(pool) => match sqlx::query_as(&play_sql)
                .bind(&s.id)
                .bind(&day_str)
                .fetch_one(pool)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les lectures.",
                    );
                }
            },
            Database::Postgres(pool) => match sqlx::query_as(&play_sql)
                .bind(&s.id)
                .bind(day_dt)
                .fetch_one(pool)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les lectures.",
                    );
                }
            },
        };

        #[allow(clippy::cast_precision_loss)]
        let hours = (seconds as f64) / 3600.0;
        let (gap_val, gap_secs) = match parse_time(&s.updated) {
            Ok(ts) => {
                #[allow(clippy::cast_precision_loss)]
                let secs = ((now - ts).num_milliseconds() as f64 / 1000.0).max(0.0);
                #[allow(clippy::cast_possible_truncation)]
                (json!(secs as i64), secs)
            }
            Err(_) => (Value::Null, 0.0),
        };

        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
        let score = {
            let mut sc = (plays as f64) * 0.15 + (active_s as f64) * 2.0
                - (transcodes as f64) * 1.5
                - (stale_s as f64) * 3.0;
            if gap_secs > 600.0 {
                sc -= 5.0;
            }
            sc.round() as i64
        };

        total_active += active_s;
        total_plays += plays;
        total_hours += hours;

        ranking.push((
            score,
            json!({
                "id": s.id,
                "name": s.name,
                "activeStreams": active_s,
                "transcodes": transcodes,
                "staleStreams": stale_s,
                "avgBitrateKbps": avg_bitrate,
                "plays24h": plays,
                "watchHours24h": hours,
                "heartbeatGapSec": gap_val,
                "healthScore": score,
            }),
        ));
    }

    ranking.sort_by_key(|a| std::cmp::Reverse(a.0));
    let public_ranking: Vec<Value> = ranking.into_iter().map(|(_, v)| v).collect();

    let err_sql = admin_recovery_bind(
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE REPLACE("createdAt",'T',' ')>=? AND "action" IN ('plugin.events.unauthorized','plugin.events.rate_limited','plugin.events.payload_too_large','plugin.events.invalid_payload','plugin.events.invalid_content_type')"#,
        state.driver(),
    );
    let total_errors: i64 = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(&err_sql)
            .bind(&day_str)
            .fetch_one(pool)
            .await
            .unwrap_or(0),
        Database::Postgres(pool) => sqlx::query_scalar(&err_sql)
            .bind(day_dt)
            .fetch_one(pool)
            .await
            .unwrap_or(0),
    };

    json_response(
        StatusCode::OK,
        &json!({
            "multiServerEnabled": true,
            "selectableServers": public_options,
            "selectedServerIds": selected,
            "scopeSource": scope_source,
            "servers": public_ranking,
            "inventory": inventory,
            "totals": {
                "activeStreams": total_active,
                "plays24h": total_plays,
                "watchHours24h": total_hours,
                "pluginErrors24h": total_errors,
            },
        }),
    )
}

async fn query_scalar_i64(db: &Database, sql: &str) -> i64 {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap_or(0),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap_or(0),
    }
}

fn parse_json_or(raw: Option<&str>, fallback: Value) -> Value {
    raw.filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(fallback)
}

fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let raw_idx = ((sorted.len() as f64) * p).ceil() as usize;
    let idx = raw_idx.saturating_sub(1).min(sorted.len() - 1);
    Some((sorted[idx] * 100.0).round() / 100.0)
}

fn positive_env(key: &str, fallback: f64) -> f64 {
    std::env::var(key)
        .ok()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(fallback)
}
