//! Security overview, paginated audit log, smart threshold settings, and
//! authentication session policy routes.
//!
//! Mirrors Go's `securityOverview`, `securityAudit`, `getSmartSettings`,
//! `updateSmartSettings`, `getSessionPolicy`, and `updateSessionPolicy` in
//! `internal/api/admin_handlers.go` plus DB queries from `internal/security/security.go`.

mod policy;

use std::time::Duration;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_core::security::{
    PluginStatus, SecurityOverviewResult, normalize_audit_pagination, plugin_online,
    plugin_timeout_from_env_or_interval,
};
use jellytrack_db::{Database, api_time, format_utc, parse_time};
use serde_json::{Map, Value, json};

use crate::responses::{bounded_int, json_error, json_response, query_map};
use crate::state::AppState;

pub use policy::{
    get_session_policy, get_smart_settings, update_session_policy, update_smart_settings,
};

type OverviewPluginRow = (Option<String>, Option<String>, Option<String>);
type AuditCountsRow = (i64, i64, i64, i64, i64, i64, i64);
type RecentSecurityRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
);
type AuditListRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

/// Resolves how long the plugin may stay silent before it is shown offline:
/// `PLUGIN_HEARTBEAT_TIMEOUT_SEC`, or 2.5 times the interval it last reported.
pub(crate) async fn resolve_plugin_timeout(db: &Database) -> Duration {
    let env_override = std::env::var("PLUGIN_HEARTBEAT_TIMEOUT_SEC").ok();
    let is_forced = env_override
        .as_deref()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .is_some_and(|seconds| seconds > 0);
    let reported = if is_forced {
        None
    } else {
        read_reported_heartbeat_interval(db).await
    };
    plugin_timeout_from_env_or_interval(env_override.as_deref(), reported)
}

/// Reads a few heartbeats because connection tests made from JellyTrack, and plugins
/// before 2.2.3, do not report an interval.
async fn read_reported_heartbeat_interval(db: &Database) -> Option<u64> {
    let sql = r#"SELECT COALESCE(CAST("details" AS TEXT),'{}') FROM "SystemHealthEvent" WHERE "kind"='monitor_ping' ORDER BY "createdAt" DESC LIMIT 5"#;
    let recent: Vec<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_all(pool).await.ok()?,
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_all(pool).await.ok()?,
    };
    recent
        .iter()
        .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter_map(|details| details.get("heartbeatIntervalSeconds")?.as_u64())
        .find(|seconds| (1..=86_400).contains(seconds))
}

/// `GET /api/admin/security/overview`
pub async fn security_overview(State(state): State<AppState>) -> Response {
    match load_security_overview(&state.db).await {
        Ok(overview) => json_response(StatusCode::OK, &overview),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la vue d'ensemble de sécurité.",
        ),
    }
}

async fn load_security_overview(db: &Database) -> Result<SecurityOverviewResult, sqlx::Error> {
    let now = Utc::now();
    let last_24h = now - ChronoDuration::hours(24);
    let month_window = now - ChronoDuration::days(30);

    let (plugin_res, timeout, counts, recent_rows) = tokio::join!(
        fetch_overview_plugin(db),
        resolve_plugin_timeout(db),
        fetch_audit_window_counts(db, last_24h, month_window),
        fetch_recent_security_rows(db),
    );

    let (seen, version, server_name) = plugin_res?.unwrap_or((None, None, None));
    let clean_opt = |opt: Option<String>| opt.filter(|s| !s.trim().is_empty());
    let seen_clean = clean_opt(seen);
    let connected = seen_clean
        .as_deref()
        .and_then(|s| parse_time(s).ok())
        .is_some_and(|ts| plugin_online(ts, now, timeout));

    let plugin = PluginStatus {
        connected,
        server_name: clean_opt(server_name),
        version: clean_opt(version),
        last_seen: seen_clean.map(api_time),
    };

    let (
        total_audit_24h,
        unauthorized_24h,
        rate_limited_24h,
        previous_key_used_24h,
        key_actions_30d,
        revocations_30d,
        policy_changes_30d,
    ) = counts;

    let mut recent_events = Vec::with_capacity(recent_rows.len());
    for (id, action, actor, ip, created_at, details) in recent_rows {
        let mut obj = Map::new();
        obj.insert("id".to_owned(), Value::String(id));
        obj.insert("action".to_owned(), Value::String(action));
        obj.insert("createdAt".to_owned(), Value::String(api_time(created_at)));
        if let Some(actor_name) = actor {
            obj.insert("actorUsername".to_owned(), Value::String(actor_name));
        }
        if let Some(ip_addr) = ip {
            obj.insert("ipAddress".to_owned(), Value::String(ip_addr));
        }
        if let Some(raw_details) = details
            && let Ok(parsed) = serde_json::from_str::<Value>(&raw_details)
        {
            obj.insert("details".to_owned(), parsed);
        }
        recent_events.push(Value::Object(obj));
    }

    Ok(SecurityOverviewResult {
        plugin,
        total_audit_24h,
        unauthorized_24h,
        rate_limited_24h,
        previous_key_used_24h,
        key_actions_30d,
        revocations_30d,
        policy_changes_30d,
        recent_security_events: recent_events,
    })
}

async fn fetch_overview_plugin(db: &Database) -> Result<Option<OverviewPluginRow>, sqlx::Error> {
    let plugin_sql = r#"SELECT CAST("pluginLastSeen" AS TEXT), "pluginVersion", "pluginServerName" FROM "GlobalSettings" WHERE "id"='global'"#;
    match db {
        Database::Sqlite(pool) => sqlx::query_as(plugin_sql).fetch_optional(pool).await,
        Database::Postgres(pool) => sqlx::query_as(plugin_sql).fetch_optional(pool).await,
    }
}

async fn fetch_audit_window_counts(
    db: &Database,
    last_24h: chrono::DateTime<Utc>,
    month_window: chrono::DateTime<Utc>,
) -> AuditCountsRow {
    let sql = db.bind(
        r#"SELECT
               CAST(COUNT(CASE WHEN "createdAt" >= ? THEN 1 END) AS BIGINT),
               CAST(COUNT(CASE WHEN "action" = 'plugin.events.unauthorized' AND "createdAt" >= ? THEN 1 END) AS BIGINT),
               CAST(COUNT(CASE WHEN "action" = 'plugin.events.rate_limited' AND "createdAt" >= ? THEN 1 END) AS BIGINT),
               CAST(COUNT(CASE WHEN "action" = 'plugin.key.previous_key_used' AND "createdAt" >= ? THEN 1 END) AS BIGINT),
               CAST(COUNT(CASE WHEN "action" IN ('plugin.key.generated', 'plugin.key.rotated') THEN 1 END) AS BIGINT),
               CAST(COUNT(CASE WHEN "action" = 'plugin.key.revoked' THEN 1 END) AS BIGINT),
               CAST(COUNT(CASE WHEN "action" = 'plugin.key.policy_updated' THEN 1 END) AS BIGINT)
           FROM "AdminAuditLog"
           WHERE "createdAt" >= ?"#,
    );
    match db {
        Database::Sqlite(pool) => {
            let day_str = format_utc(last_24h);
            let month_str = format_utc(month_window);
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(&day_str)
                .bind(&day_str)
                .bind(&day_str)
                .bind(&day_str)
                .bind(&month_str)
                .fetch_one(pool)
                .await
                .unwrap_or((0, 0, 0, 0, 0, 0, 0))
        }
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(last_24h)
            .bind(last_24h)
            .bind(last_24h)
            .bind(last_24h)
            .bind(month_window)
            .fetch_one(pool)
            .await
            .unwrap_or((0, 0, 0, 0, 0, 0, 0)),
    }
}

async fn fetch_recent_security_rows(db: &Database) -> Vec<RecentSecurityRow> {
    let recent_sql = r#"SELECT "id", "action", "actorUsername", "ipAddress", CAST("createdAt" AS TEXT), CAST("details" AS TEXT)
                        FROM "AdminAuditLog"
                        WHERE "action" IN ('plugin.events.unauthorized', 'plugin.events.rate_limited', 'plugin.events.payload_too_large', 'plugin.events.invalid_payload')
                        ORDER BY "createdAt" DESC
                        LIMIT 10"#;
    match db {
        Database::Sqlite(pool) => sqlx::query_as(recent_sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(recent_sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    }
}

/// `GET /api/admin/security/audit`
pub async fn security_audit(State(state): State<AppState>, uri: Uri) -> Response {
    let query = query_map(&uri);
    let page_num = bounded_int(query.get("page").map(String::as_str), 1, 1, 1_000);
    let page_size = bounded_int(query.get("pageSize").map(String::as_str), 25, 1, 100);
    let action = query.get("action").map_or("", |s| s.trim());
    let actor = query.get("actor").map_or("", |s| s.trim());

    match list_audit_logs(&state.db, page_num, page_size, action, actor).await {
        Ok((logs, total)) => json_response(
            StatusCode::OK,
            &json!({
                "logs": logs,
                "total": total,
                "page": page_num,
                "pageSize": page_size,
            }),
        ),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les logs d'audit.",
        ),
    }
}

async fn list_audit_logs(
    db: &Database,
    page: i64,
    page_size: i64,
    action_filter: &str,
    actor_filter: &str,
) -> Result<(Vec<Value>, i64), sqlx::Error> {
    let (_, limit, offset) = normalize_audit_pagination(page, page_size);
    let mut conditions = Vec::new();
    let mut str_args: Vec<String> = Vec::new();

    if !action_filter.is_empty() {
        conditions.push(r#""action" = ?"#);
        str_args.push(action_filter.to_owned());
    }
    if !actor_filter.is_empty() {
        conditions.push(r#"("actorUsername" = ? OR "actorUserId" = ?)"#);
        str_args.push(actor_filter.to_owned());
        str_args.push(actor_filter.to_owned());
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    let count_sql = db.bind(format!(
        r#"SELECT COUNT(*) FROM "AdminAuditLog" {where_clause}"#
    ));
    let list_sql = db.bind(format!(
        r#"SELECT "id", "action", "actorUserId", "actorUsername", "target", "ipAddress", CAST("details" AS TEXT), CAST("createdAt" AS TEXT)
           FROM "AdminAuditLog"
           {where_clause}
           ORDER BY "createdAt" DESC
           LIMIT ? OFFSET ?"#
    ));

    let count_fut = async {
        match db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*count_sql));
                for arg in &str_args {
                    q = q.bind(arg);
                }
                q.fetch_one(pool).await
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*count_sql));
                for arg in &str_args {
                    q = q.bind(arg);
                }
                q.fetch_one(pool).await
            }
        }
    };

    let rows_fut = async {
        match db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_as::<_, AuditListRow>(sqlx::AssertSqlSafe(&*list_sql));
                for arg in &str_args {
                    q = q.bind(arg);
                }
                q.bind(limit).bind(offset).fetch_all(pool).await
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_as::<_, AuditListRow>(sqlx::AssertSqlSafe(&*list_sql));
                for arg in &str_args {
                    q = q.bind(arg);
                }
                q.bind(limit).bind(offset).fetch_all(pool).await
            }
        }
    };

    let (total, rows) = tokio::try_join!(count_fut, rows_fut)?;
    let out = rows.into_iter().map(audit_row_to_json).collect();
    Ok((out, total))
}

fn audit_row_to_json(row: AuditListRow) -> Value {
    let (id, action, uid, uname, target, ip, details, created_at) = row;
    let mut obj = Map::new();
    obj.insert("id".to_owned(), Value::String(id));
    obj.insert("action".to_owned(), Value::String(action));
    obj.insert("createdAt".to_owned(), Value::String(api_time(created_at)));
    if let Some(v) = uid {
        obj.insert("actorUserId".to_owned(), Value::String(v));
    }
    if let Some(v) = uname {
        obj.insert("actorUsername".to_owned(), Value::String(v));
    }
    if let Some(v) = target {
        obj.insert("target".to_owned(), Value::String(v));
    }
    if let Some(v) = ip {
        obj.insert("ipAddress".to_owned(), Value::String(v));
    }
    if let Some(raw) = details
        && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
    {
        obj.insert("details".to_owned(), parsed);
    }
    Value::Object(obj)
}

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;

    use super::read_reported_heartbeat_interval;

    #[tokio::test]
    async fn manual_probe_does_not_hide_the_reported_interval() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let pool = test_db.as_sqlite().unwrap();
        for sql in [
            r#"INSERT INTO "SystemHealthState"("id") VALUES('global') ON CONFLICT DO NOTHING"#,
            r#"INSERT INTO "SystemHealthEvent"("id","source","kind","message","details","createdAt") VALUES
                ('plugin','monitor','monitor_ping','ok','{"heartbeatIntervalSeconds":3600}','2026-01-01T10:00:00Z'),
                ('probe','monitor','monitor_ping','ok','{"heartbeatIntervalSeconds":null}','2026-01-01T10:05:00Z')"#,
        ] {
            sqlx::query(sql).execute(pool).await.unwrap();
        }
        assert_eq!(
            read_reported_heartbeat_interval(test_db.db()).await,
            Some(3600)
        );
    }
}
