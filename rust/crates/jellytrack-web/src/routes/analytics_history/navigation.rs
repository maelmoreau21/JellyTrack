//! Navigation presentation context (`GET /api/navigation`).
//!
//! Mirrors Go's `internal/api/navigation.go`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use jellytrack_auth::AuthenticatedPrincipal;
use jellytrack_db::Database;
use jellytrack_stats::filter::configured_timezone;
use serde_json::json;
use sqlx::Row;

use crate::newsletter_access::newsletter_permissions;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

/// `GET /api/navigation` (user-protected).
///
/// Exposes only presentation context (`multiServer`, `wrappedVisible`,
/// `appVersion`, newsletter permissions), never administrator settings or secrets.
pub async fn navigation_handler(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    let settings_sql = r#"SELECT "wrappedVisible", "wrappedPeriodEnabled", "wrappedStartMonth", "wrappedStartDay", "wrappedEndMonth", "wrappedEndDay" FROM "GlobalSettings" WHERE "id"='global'"#;
    let (settings_opt, servers_res, newsletter) = tokio::join!(
        fetch_wrapped_settings(&state.db, settings_sql),
        count_servers(&state.db),
        newsletter_permissions(&state.db, &principal),
    );

    let wrapped = match settings_opt {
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

    let Ok(servers) = servers_res else {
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
            "newsletterVisible": newsletter.view,
            "newsletterPost": newsletter.post,
            "appVersion": version,
        }),
    )
}

async fn count_servers(db: &Database) -> Result<i64, sqlx::Error> {
    let servers_sql = r#"SELECT COUNT(*) FROM "Server""#;
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(servers_sql).fetch_one(pool).await,
        Database::Postgres(pool) => sqlx::query_scalar(servers_sql).fetch_one(pool).await,
    }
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
            let row = sqlx::query(sqlx::AssertSqlSafe(sql))
                .fetch_optional(pool)
                .await
                .ok()??;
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
            let row = sqlx::query(sqlx::AssertSqlSafe(sql))
                .fetch_optional(pool)
                .await
                .ok()??;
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

    let midnight = |year: i32, month: i32, day: i32| {
        let naive = calendar_date(year, month, day)?.and_hms_opt(0, 0, 0)?;
        now.timezone().from_local_datetime(&naive).earliest()
    };
    match (midnight(year, sm, sd), midnight(end_year, em, ed)) {
        (Some(start), Some(end)) => *now >= start && *now <= end,
        _ => false,
    }
}

/// A day missing from this month becomes the first of the next one: settings
/// accept 29 February, which only exists in leap years.
fn calendar_date(year: i32, month: i32, day: i32) -> Option<NaiveDate> {
    let (month, day) = (u32::try_from(month).ok()?, u32::try_from(day).ok()?);
    NaiveDate::from_ymd_opt(year, month, day)
        .or_else(|| NaiveDate::from_ymd_opt(year, month + 1, 1))
}
