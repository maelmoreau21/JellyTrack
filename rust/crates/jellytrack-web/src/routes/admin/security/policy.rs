//! Smart security threshold settings and authentication session policy routes.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::Utc;
use jellytrack_auth::Principal;
use jellytrack_db::{Database, api_time, format_utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::routes::settings_servers::settings_tx::{SettingsUpdate, apply_settings_update};
use crate::state::AppState;

const MAX_SMART_SETTINGS_BODY: usize = 16_384;
const MAX_POLICY_BODY: usize = 4_096;

#[derive(Deserialize)]
struct SmartSettingsBody {
    thresholds: Option<Map<String, Value>>,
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

/// `GET /api/admin/security/smart-settings`
pub async fn get_smart_settings(State(state): State<AppState>) -> Response {
    json_response(
        StatusCode::OK,
        &json!({ "thresholds": read_thresholds(&state.db).await }),
    )
}

/// Returns the stored thresholds over the default security ones.
async fn read_thresholds(db: &Database) -> Map<String, Value> {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };

    let mut thresholds = Map::from_iter([
        ("ipAttemptThreshold".to_owned(), json!(50)),
        ("ipWindowMinutes".to_owned(), json!(60)),
        ("newCountryGraceMinutes".to_owned(), json!(120)),
    ]);
    if let Some(stored) = raw
        .flatten()
        .and_then(|text| serde_json::from_str::<Map<String, Value>>(&text).ok())
    {
        thresholds.extend(stored);
    }
    thresholds
}

/// `PATCH /api/admin/security/smart-settings`
pub async fn update_smart_settings(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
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

    let update = SettingsUpdate {
        thresholds: Some(thresholds.clone()),
        ..SettingsUpdate::default()
    };
    if let Err((status, msg)) = apply_settings_update(&state.db, update).await {
        return json_error(status, msg);
    }

    let details = Value::Object(thresholds);
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "admin.security.smart_settings.updated",
        None,
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "success": true, "thresholds": read_thresholds(&state.db).await }),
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

/// `PATCH|POST /api/admin/auth/session-policy`
pub async fn update_session_policy(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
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

    if let Err((status, msg)) =
        apply_session_policy_tx(&state.db, revoke_all, remember, now, &now_str).await
    {
        return json_error(status, msg);
    }

    if revoke_all {
        let details = json!({ "revokedAt": now_str });
        record_audit(
            &state,
            principal.as_ref().map(|Extension(p)| p),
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

async fn apply_session_policy_tx(
    db: &Database,
    revoke_all: bool,
    remember: Option<bool>,
    now: chrono::DateTime<Utc>,
    now_str: &str,
) -> Result<(), (StatusCode, &'static str)> {
    const ERR_POLICY: (StatusCode, &str) = (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Impossible de modifier la politique de session.",
    );
    const ERR_REVOKE: (StatusCode, &str) = (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Impossible de révoquer les sessions.",
    );

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await.map_err(|_| ERR_POLICY)?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await
            .map_err(|_| ERR_POLICY)?;
            if revoke_all {
                sqlx::query(r#"DELETE FROM "AuthSession""#)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| ERR_REVOKE)?;
                sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authSessionsRevokedAt"=? WHERE "id"='global'"#,
                )
                .bind(now_str)
                .execute(&mut *tx)
                .await
                .map_err(|_| ERR_REVOKE)?;
            }
            if let Some(flag) = remember {
                sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authRememberThirtyDaysEnabled"=? WHERE "id"='global'"#,
                )
                .bind(i64::from(flag))
                .execute(&mut *tx)
                .await
                .map_err(|_| ERR_POLICY)?;
            }
            tx.commit().await.map_err(|_| ERR_POLICY)
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await.map_err(|_| ERR_POLICY)?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await
            .map_err(|_| ERR_POLICY)?;
            if revoke_all {
                sqlx::query(r#"DELETE FROM "AuthSession""#)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| ERR_REVOKE)?;
                sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authSessionsRevokedAt"=$1 WHERE "id"='global'"#,
                )
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|_| ERR_REVOKE)?;
            }
            if let Some(flag) = remember {
                sqlx::query(
                    r#"UPDATE "GlobalSettings" SET "authRememberThirtyDaysEnabled"=$1 WHERE "id"='global'"#,
                )
                .bind(flag)
                .execute(&mut *tx)
                .await
                .map_err(|_| ERR_POLICY)?;
            }
            tx.commit().await.map_err(|_| ERR_POLICY)
        }
    }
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
        Some((rem, rev)) => (rem, rev.filter(|s| !s.is_empty()).map(api_time)),
        None => (false, None),
    }
}
