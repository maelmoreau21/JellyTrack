//! Security overview, paginated audit log, smart threshold settings, and
//! authentication session policy routes.
//!
//! Mirrors Go's `securityOverview`, `securityAudit`, `getSmartSettings`,
//! `updateSmartSettings`, `getSessionPolicy`, and `updateSessionPolicy` in
//! `internal/api/admin_handlers.go` plus DB queries from `internal/security/security.go`.

use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_auth::Principal;
use jellytrack_core::security::{
    PluginStatus, SecurityOverviewResult, normalize_audit_pagination, plugin_online,
    plugin_timeout_from_env_or_interval,
};
use jellytrack_db::{Database, format_utc, parse_time};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::audit::record_audit;
use crate::responses::{bounded_int, json_error, json_response, query_map};
use crate::state::AppState;

const MAX_SMART_SETTINGS_BODY: usize = 16_384;
const MAX_POLICY_BODY: usize = 4_096;

type OverviewPluginRow = (Option<String>, Option<String>, Option<String>);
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

/// Resolves the effective plugin heartbeat timeout from
/// `PLUGIN_HEARTBEAT_TIMEOUT_SEC` or the last `monitor_ping` interval.
pub(crate) async fn resolve_plugin_timeout(db: &Database) -> Duration {
    let env_override = std::env::var("PLUGIN_HEARTBEAT_TIMEOUT_SEC").ok();
    let reported_interval = read_reported_heartbeat_interval(db).await;
    plugin_timeout_from_env_or_interval(env_override.as_deref(), reported_interval)
}

async fn read_reported_heartbeat_interval(db: &Database) -> Option<u64> {
    let sql = r#"SELECT CAST("details" AS TEXT) FROM "SystemHealthEvent" WHERE "kind"='monitor_ping' ORDER BY "createdAt" DESC LIMIT 1"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };
    let text = raw.flatten()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    parsed
        .get("heartbeatIntervalSeconds")
        .and_then(Value::as_u64)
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

#[allow(clippy::too_many_lines)]
async fn load_security_overview(db: &Database) -> Result<SecurityOverviewResult, sqlx::Error> {
    let now = Utc::now();
    let last_24h = now - ChronoDuration::hours(24);
    let month_window = now - ChronoDuration::days(30);

    let plugin_sql = r#"SELECT CAST("pluginLastSeen" AS TEXT), "pluginVersion", "pluginServerName" FROM "GlobalSettings" WHERE "id"='global'"#;
    let plugin_row: Option<OverviewPluginRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(plugin_sql).fetch_optional(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(plugin_sql).fetch_optional(pool).await?,
    };

    let (seen, version, server_name) = plugin_row.unwrap_or((None, None, None));
    let clean_opt = |opt: Option<String>| opt.filter(|s| !s.trim().is_empty());
    let seen_clean = clean_opt(seen);
    let timeout = resolve_plugin_timeout(db).await;
    let connected = seen_clean
        .as_deref()
        .and_then(|s| parse_time(s).ok())
        .is_some_and(|ts| plugin_online(ts, now, timeout));

    let plugin = PluginStatus {
        connected,
        server_name: clean_opt(server_name),
        version: clean_opt(version),
        last_seen: seen_clean,
    };

    let total_audit_24h = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "createdAt" >= ?"#,
        last_24h,
    )
    .await;
    let unauthorized_24h = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" = 'plugin.events.unauthorized' AND "createdAt" >= ?"#,
        last_24h,
    )
    .await;
    let rate_limited_24h = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" = 'plugin.events.rate_limited' AND "createdAt" >= ?"#,
        last_24h,
    )
    .await;
    let previous_key_used_24h = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" = 'plugin.key.previous_key_used' AND "createdAt" >= ?"#,
        last_24h,
    )
    .await;
    let key_actions_30d = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" IN ('plugin.key.generated', 'plugin.key.rotated') AND "createdAt" >= ?"#,
        month_window,
    )
    .await;
    let revocations_30d = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" = 'plugin.key.revoked' AND "createdAt" >= ?"#,
        month_window,
    )
    .await;
    let policy_changes_30d = count_audit_since(
        db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" = 'plugin.key.policy_updated' AND "createdAt" >= ?"#,
        month_window,
    )
    .await;

    let recent_sql = r#"SELECT "id", "action", "actorUsername", "ipAddress", CAST("createdAt" AS TEXT), CAST("details" AS TEXT)
                        FROM "AdminAuditLog"
                        WHERE "action" IN ('plugin.events.unauthorized', 'plugin.events.rate_limited', 'plugin.events.payload_too_large', 'plugin.events.invalid_payload')
                        ORDER BY "createdAt" DESC
                        LIMIT 10"#;
    let recent_rows: Vec<RecentSecurityRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(recent_sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(recent_sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    let mut recent_events = Vec::with_capacity(recent_rows.len());
    for (id, action, actor, ip, created_at, details) in recent_rows {
        let mut obj = Map::new();
        obj.insert("id".to_owned(), Value::String(id));
        obj.insert("action".to_owned(), Value::String(action));
        obj.insert("createdAt".to_owned(), Value::String(created_at));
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

async fn count_audit_since(db: &Database, raw_sql: &str, since: chrono::DateTime<Utc>) -> i64 {
    let bound = db.bind(raw_sql);
    let since_str = format_utc(since);
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(&bound)
            .bind(&since_str)
            .fetch_one(pool)
            .await
            .unwrap_or(0),
        Database::Postgres(pool) => sqlx::query_scalar(&bound)
            .bind(since)
            .fetch_one(pool)
            .await
            .unwrap_or(0),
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

    let count_sql = db.bind(&format!(
        r#"SELECT COUNT(*) FROM "AdminAuditLog" {where_clause}"#
    ));
    let total: i64 = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(&count_sql);
            for arg in &str_args {
                q = q.bind(arg);
            }
            q.fetch_one(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(&count_sql);
            for arg in &str_args {
                q = q.bind(arg);
            }
            q.fetch_one(pool).await?
        }
    };

    let list_sql = db.bind(&format!(
        r#"SELECT "id", "action", "actorUserId", "actorUsername", "target", "ipAddress", CAST("details" AS TEXT), CAST("createdAt" AS TEXT)
           FROM "AdminAuditLog"
           {where_clause}
           ORDER BY "createdAt" DESC
           LIMIT ? OFFSET ?"#
    ));

    let rows: Vec<AuditListRow> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&list_sql);
            for arg in &str_args {
                q = q.bind(arg);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&list_sql);
            for arg in &str_args {
                q = q.bind(arg);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await?
        }
    };

    let mut out = Vec::with_capacity(rows.len());
    for (id, action, uid, uname, target, ip, details, created_at) in rows {
        let mut obj = Map::new();
        obj.insert("id".to_owned(), Value::String(id));
        obj.insert("action".to_owned(), Value::String(action));
        obj.insert("createdAt".to_owned(), Value::String(created_at));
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
        out.push(Value::Object(obj));
    }

    Ok((out, total))
}

/// `GET /api/admin/security/smart-settings`
pub async fn get_smart_settings(State(state): State<AppState>) -> Response {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };

    let mut defaults = Map::new();
    defaults.insert("ipAttemptThreshold".to_owned(), json!(50));
    defaults.insert("ipWindowMinutes".to_owned(), json!(60));
    defaults.insert("newCountryGraceMinutes".to_owned(), json!(120));

    if let Some(Some(text)) = raw
        && let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(&text)
    {
        for (k, v) in parsed {
            defaults.insert(k, v);
        }
    }

    json_response(
        StatusCode::OK,
        &json!({ "thresholds": Value::Object(defaults) }),
    )
}

#[derive(Deserialize)]
struct SmartSettingsBody {
    thresholds: Option<Map<String, Value>>,
}

/// `PATCH /api/admin/security/smart-settings`
#[allow(clippy::too_many_lines)]
pub async fn update_smart_settings(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SMART_SETTINGS_BODY {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let Ok(parsed) = serde_json::from_slice::<SmartSettingsBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };
    let Some(thresholds) = parsed.thresholds.filter(|t| !t.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "Seuils requis.");
    };

    for (key, value) in &thresholds {
        let allowed = matches!(
            key.as_str(),
            "ipAttemptThreshold" | "ipWindowMinutes" | "newCountryGraceMinutes"
        );
        let valid_num = value
            .as_f64()
            .is_some_and(|n| (1.0..=100_000.0).contains(&n) && n.fract() == 0.0 && n.is_finite());
        if !allowed || !valid_num {
            return json_error(StatusCode::BAD_REQUEST, format!("Seuil invalide: {key}"));
        }
    }

    // Merge into existing resolutionThresholds so sibling sections (e.g.
    // completionRules, schedulerIntervals) are preserved cleanly.
    let existing_sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let existing_raw: Option<Option<String>> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(existing_sql)
            .fetch_optional(pool)
            .await
            .ok(),
        Database::Postgres(pool) => sqlx::query_scalar(existing_sql)
            .fetch_optional(pool)
            .await
            .ok(),
    };
    let mut merged = existing_raw
        .flatten()
        .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
        .unwrap_or_default();
    for (k, v) in &thresholds {
        merged.insert(k.clone(), v.clone());
    }
    let Ok(serialized) = serde_json::to_string(&merged) else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de sauvegarder les seuils.",
        );
    };

    let now = Utc::now();
    let now_str = format_utc(now);
    let save_res = match &state.db {
        Database::Sqlite(pool) => {
            let _ = sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING"#,
            )
            .execute(pool)
            .await;
            sqlx::query(
                r#"UPDATE "GlobalSettings" SET "resolutionThresholds"=?, "updatedAt"=? WHERE "id"='global'"#,
            )
            .bind(&serialized)
            .bind(&now_str)
            .execute(pool)
            .await
            .map(|_| ())
        }
        Database::Postgres(pool) => {
            let _ = sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING"#,
            )
            .execute(pool)
            .await;
            sqlx::query(
                r#"UPDATE "GlobalSettings" SET "resolutionThresholds"=$1::jsonb, "updatedAt"=$2 WHERE "id"='global'"#,
            )
            .bind(&serialized)
            .bind(now)
            .execute(pool)
            .await
            .map(|_| ())
        }
    };

    if save_res.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de sauvegarder les seuils.",
        );
    }

    let details = Value::Object(thresholds);
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "admin.security.smart_settings.updated",
        None,
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "success": true, "thresholds": merged }),
    )
}

/// `GET /api/admin/auth/session-policy`
pub async fn get_session_policy(State(state): State<AppState>) -> Response {
    let (rem, rev) = read_session_policy(&state.db).await;
    json_response(
        StatusCode::OK,
        &json!({
            "rememberSessionsExpireAfterDays": rem,
            "sessionsRevokedAt": rev,
            "rememberThirtyDays": rem,
            "revokedAt": rev,
        }),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionPolicyBody {
    #[serde(default)]
    action: String,
    remember_sessions_expire_after_days: Option<bool>,
    remember_thirty_days: Option<bool>,
    revoke_all_sessions: Option<bool>,
}

/// `PATCH|POST /api/admin/auth/session-policy`
#[allow(clippy::too_many_lines)]
pub async fn update_session_policy(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_POLICY_BODY {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let Ok(parsed) = serde_json::from_slice::<SessionPolicyBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };

    let revoke_all = parsed.action == "revoke_all" || parsed.revoke_all_sessions == Some(true);
    let remember = parsed
        .remember_sessions_expire_after_days
        .or(parsed.remember_thirty_days);

    let now = Utc::now();
    let now_str = format_utc(now);

    let tx_res: Result<(), (StatusCode, &'static str)> = match &state.db {
        Database::Sqlite(pool) => {
            let Ok(mut tx) = pool.begin().await else {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                );
            };
            if sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await
            .is_err()
            {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                );
            }
            if revoke_all {
                if sqlx::query(r#"DELETE FROM "AuthSession""#)
                    .execute(&mut *tx)
                    .await
                    .is_err()
                {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de révoquer les sessions.",
                    );
                }
                if sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authSessionsRevokedAt"=? WHERE "id"='global'"#,
                )
                .bind(&now_str)
                .execute(&mut *tx)
                .await
                .is_err()
                {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de révoquer les sessions.",
                    );
                }
            }
            if let Some(flag) = remember
                && sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authRememberThirtyDaysEnabled"=? WHERE "id"='global'"#,
                )
                .bind(i64::from(flag))
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                );
            }
            tx.commit().await.map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                )
            })
        }
        Database::Postgres(pool) => {
            let Ok(mut tx) = pool.begin().await else {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                );
            };
            if sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await
            .is_err()
            {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                );
            }
            if revoke_all {
                if sqlx::query(r#"DELETE FROM "AuthSession""#)
                    .execute(&mut *tx)
                    .await
                    .is_err()
                {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de révoquer les sessions.",
                    );
                }
                if sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authSessionsRevokedAt"=$1 WHERE "id"='global'"#,
                )
                .bind(now)
                .execute(&mut *tx)
                .await
                .is_err()
                {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de révoquer les sessions.",
                    );
                }
            }
            if let Some(flag) = remember
                && sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authRememberThirtyDaysEnabled"=$1 WHERE "id"='global'"#,
                )
                .bind(flag)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                );
            }
            tx.commit().await.map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de modifier la politique de session.",
                )
            })
        }
    };

    if let Err((status, msg)) = tx_res {
        return json_error(status, msg);
    }

    if revoke_all {
        let details = json!({ "revokedAt": now_str });
        record_audit(
            &state,
            principal.as_ref().map(|Extension(p)| p),
            &headers,
            None,
            "Auth sessions revoked",
            None,
            Some(&details),
        )
        .await;
    }
    if let Some(flag) = remember {
        let details = json!({ "rememberSessionsExpireAfterDays": flag });
        record_audit(
            &state,
            principal.as_ref().map(|Extension(p)| p),
            &headers,
            None,
            "Auth session policy updated",
            None,
            Some(&details),
        )
        .await;
    }

    let (rem, rev) = read_session_policy(&state.db).await;
    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "rememberSessionsExpireAfterDays": rem,
            "sessionsRevokedAt": rev,
        }),
    )
}

async fn read_session_policy(db: &Database) -> (bool, Option<String>) {
    let sql = r#"SELECT "authRememberThirtyDaysEnabled", CAST("authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let row: Option<(bool, Option<String>)> = match db {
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
    match row {
        Some((rem, rev)) => (rem, rev.filter(|s| !s.is_empty())),
        None => (false, None),
    }
}
