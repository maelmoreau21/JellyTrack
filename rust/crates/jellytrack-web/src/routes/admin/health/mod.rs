//! Admin health dashboard, plugin health diagnostics/probe, and multi-server
//! comparison endpoints.

mod alerts;
mod compare;
mod plugin;

use std::time::Instant;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{SecondsFormat, Utc};
use jellytrack_auth::Principal;
use jellytrack_backup::{get_backup_directory, list_auto_backups};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, list_text, parse_time};
use jellytrack_plugin::PluginRequest;
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub use compare::server_compare;
pub use plugin::get_plugin_health;

use crate::audit::record_audit;
use crate::multiserver::server_connection_info;
use crate::responses::{json_error, json_response, parse_string_list};
use crate::state::AppState;

const MAX_PROBE_BODY: usize = 4_096;

type HealthStateRow = (Option<String>, Option<String>, Option<String>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginHealthActionBody {
    #[serde(default)]
    action: String,
    #[serde(default, alias = "apiKey", alias = "APIKey")]
    api_key: String,
}

/// SQLite form of a bound compared with `REPLACE(col, 'T', ' ')`.
pub(super) const SPACED_TIME: &str = "%Y-%m-%d %H:%M:%S";

/// Adapts SQLite `REPLACE(col, 'T', ' ')` timestamp comparison to native
/// PostgreSQL timestamp columns when running on PostgreSQL.
pub(super) fn admin_recovery_bind(query: &str, driver: DatabaseDriver) -> String {
    let adjusted = if driver == DatabaseDriver::Postgres {
        let mut s = query.to_owned();
        for col in [r#""createdAt""#, r#""lastPingAt""#] {
            s = s.replace(&format!("REPLACE({col},'T',' ')"), col);
        }
        s
    } else {
        query.to_owned()
    };
    jellytrack_db::bind_query(adjusted, driver).into_owned()
}

/// `GET /api/admin/health`
pub async fn admin_health(State(state): State<AppState>) -> Response {
    let db = &state.db;
    let joined = tokio::try_join!(
        async {
            health_summary(db)
                .await
                .map_err(|_| "Cannot read server health")
        },
        async {
            alerts::fetch_orphan_playbacks(db)
                .await
                .map_err(|_| "Impossible de lire les lectures orphelines.")
        },
        async {
            alerts::build_anomaly_timeline(db)
                .await
                .map_err(|_| "Impossible de lire les événements système.")
        },
        async {
            alerts::fetch_recent_health_events(db)
                .await
                .map_err(|_| "Impossible de lire les événements récents.")
        },
        async {
            alerts::fetch_security_alerts(db)
                .await
                .map_err(|_| "Impossible de lire les anomalies de sécurité.")
        },
    );

    let (mut result, orphans, timeline, events, security_alerts) = match joined {
        Ok(tuple) => tuple,
        Err(msg) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, msg),
    };

    result.insert("orphanPlaybacks".to_owned(), Value::Array(orphans));
    result.insert("recentEvents".to_owned(), Value::Array(events));
    result.insert("anomalyTimeline".to_owned(), Value::Array(timeline));
    result.insert("securityAlerts".to_owned(), Value::Array(security_alerts));

    json_response(StatusCode::OK, &Value::Object(result))
}

async fn health_summary(db: &Database) -> Result<Map<String, Value>, String> {
    let orphan_sql = r#"SELECT COUNT(*) FROM "PlaybackHistory" p
                        WHERE p."endedAt" IS NULL
                          AND NOT EXISTS(
                              SELECT 1 FROM "ActiveStream" a
                              WHERE a."serverId"=p."serverId"
                                AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND a."userId"=p."userId" AND a."mediaId"=p."mediaId"))
                          )"#;

    let (ping_res, active_streams, open_orphans, state_row, excl_raw, connections_res) = tokio::join!(
        db.ping(),
        query_scalar_i64(db, r#"SELECT COUNT(*) FROM "ActiveStream""#),
        query_scalar_i64(db, orphan_sql),
        fetch_health_state(db),
        fetch_excluded_libraries_raw(db),
        server_connection_info(db),
    );

    let db_status = if ping_res.is_ok() {
        "healthy"
    } else {
        "unreachable"
    };
    let (mon_raw, sync_raw, backup_raw) = state_row.unwrap_or((None, None, None));
    let monitor_state = stored_state(
        mon_raw.as_deref(),
        json!({ "status": "idle", "lastPollAt": null }),
    );
    let sync_state = stored_state(sync_raw.as_deref(), json!({ "status": "ok" }));
    let mut backup_state = stored_state(backup_raw.as_deref(), json!({ "status": "ok" }));
    count_manual_backups(&mut backup_state);
    let connections = connections_res.map_err(|e| e.to_string())?;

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

async fn fetch_health_state(db: &Database) -> Option<HealthStateRow> {
    let state_sql = r#"SELECT CAST("monitor" AS TEXT), CAST("sync" AS TEXT), CAST("backup" AS TEXT) FROM "SystemHealthState" WHERE "id"='global'"#;
    match db {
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
    }
}

async fn fetch_excluded_libraries_raw(db: &Database) -> String {
    let excl_sql = format!(
        r#"SELECT {} FROM "GlobalSettings" WHERE "id"='global'"#,
        list_text(db.driver(), r#""excludedLibraries""#)
    );
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(&*excl_sql))
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        Database::Postgres(pool) => {
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(&*excl_sql))
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
        }
    }
}

async fn query_scalar_i64(db: &Database, sql: &str) -> i64 {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .unwrap_or(0),
        Database::Postgres(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .unwrap_or(0),
    }
}

/// The stored state only knows the automatic backups: a more recent file made by hand is
/// the last backup too.
fn count_manual_backups(state: &mut Value) {
    let newest = get_backup_directory()
        .and_then(|directory| list_auto_backups(&directory))
        .ok()
        .and_then(|backups| backups.into_iter().next());
    let time = |text: &str| parse_time(text).ok();
    if let Some(backup) = newest
        && time(&backup.date) > state["lastSuccessAt"].as_str().and_then(time)
    {
        state["lastSuccessAt"] = json!(backup.date);
        state["lastFileName"] = json!(backup.name);
    }
}

/// Lays a stored state over its defaults: a job that never ran is stored as `{}`.
fn stored_state(raw: Option<&str>, mut state: Value) -> Value {
    if let Some(fields) = state.as_object_mut()
        && let Some(stored) = raw.and_then(|text| serde_json::from_str::<Map<_, _>>(text).ok())
    {
        fields.extend(stored);
    }
    state
}

/// `POST /api/admin/plugin/health` — runs `test_connection` or `force_heartbeat`
/// directly against `state.plugin`.
pub async fn post_plugin_health(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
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

    let mut req = if parsed.action == "force_heartbeat" {
        match build_force_heartbeat_request(&state.db, parsed.api_key.trim()).await {
            Ok(req) => req,
            Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
        }
    } else {
        PluginRequest {
            method: "GET".to_owned(),
            content_type: None,
            ..PluginRequest::default()
        }
    };

    // A refused key is audited and rate limited under the administrator's address.
    req.remote_addr = principal
        .as_ref()
        .map_or_default(|Extension(p)| p.client_ip.clone());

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

async fn build_force_heartbeat_request(
    db: &Database,
    key: &str,
) -> Result<PluginRequest, &'static str> {
    if key.is_empty() {
        return Err("Clé API requise.");
    }
    let srv_sql = r#"SELECT "jellyfinServerId","name","url" FROM "Server" WHERE "isActive"=TRUE ORDER BY "createdAt" LIMIT 1"#;
    let srv: Option<(String, String, String)> = match db {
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
        return Err("Serveur Jellyfin actif requis.");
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

    Ok(PluginRequest {
        method: "POST".to_owned(),
        content_type: Some("application/json".to_owned()),
        authorization: Some(format!("Bearer {key}")),
        content_length: Some(payload.len()),
        body: payload,
        ..PluginRequest::default()
    })
}
