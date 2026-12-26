//! Canonical annual Wrapped aggregation, visibility checks, and DB queries.
//!
//! Single source of truth used by both `routes::analytics_history` and
//! `routes::users` (`/api/wrapped/{id}`, `/api/me/wrapped`).
//! Mirrors Go's `internal/api/analytics_recovery.go` and `personal_accounts.go`.

mod aggregate;

use std::collections::HashMap;
use std::hash::BuildHasher;

use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Datelike, NaiveDate, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use jellytrack_auth::Principal;
use jellytrack_db::{Database, list_text};
use jellytrack_stats::filter::configured_timezone;
use jellytrack_stats::zapping_clause;
use serde::Serialize;
use serde_json::Value;
use sqlx::Row;

use crate::library_access::{SqlFilterClause, library_access_clause_fresh};
use crate::responses::{excluded_libraries_clause, json_error, json_response};
use crate::routes::analytics_history::navigation::historical_wrapped_visible;
use crate::state::AppState;

use aggregate::{WrappedRow, build_wrapped_payload};

/// Ranked entity returned in Wrapped top-5 lists.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedRank {
    /// Display title.
    pub title: String,
    /// Alias display name.
    pub name: String,
    /// Optional Jellyfin item ID.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jellyfin_id: String,
    /// Optional owning server ID.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub server_id: String,
    /// Optional artist name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    /// Total watched seconds.
    pub seconds: i64,
    /// Total watched hours.
    pub hours: f64,
    /// Total play count.
    pub plays: i64,
    /// Alias play count.
    pub count: i64,
}

/// Account identity fields passed into [`recovered_wrapped`] and [`wrapped_accounts`].
#[derive(Debug, Clone, Copy)]
pub struct WrappedTarget<'a> {
    /// Internal user ID.
    pub uid: &'a str,
    /// Display username.
    pub username: &'a str,
    /// Jellyfin user ID.
    pub jellyfin_user_id: &'a str,
    /// Owning server ID.
    pub server_id: &'a str,
}

/// Attaches `Cache-Control: private, no-store` to a Wrapped response.
pub fn private_no_store(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    resp
}

/// Current time in the timezone that defines the Wrapped year and window.
fn wrapped_now() -> DateTime<Tz> {
    Utc::now().with_timezone(&configured_timezone())
}

/// Parses and validates `?year=YYYY` (`2000..=2100`, defaulting to the current year
/// in the configured timezone).
pub fn parse_wrapped_year<S: BuildHasher>(
    query: &HashMap<String, String, S>,
) -> Result<i32, &'static str> {
    wrapped_year_at(query, &wrapped_now())
}

fn wrapped_year_at<S: BuildHasher>(
    query: &HashMap<String, String, S>,
    now: &DateTime<Tz>,
) -> Result<i32, &'static str> {
    let Some(raw) = query.get("year").filter(|s| !s.is_empty()) else {
        return Ok(now.year());
    };
    let parsed = raw.parse::<i32>().map_err(|_| "invalid year")?;
    if (2000..=2100).contains(&parsed) {
        Ok(parsed)
    } else {
        Err("year out of range")
    }
}

type WrappedSettingsRow = (bool, bool, i64, i64, i64, i64);

/// Enforces `GlobalSettings` Wrapped visibility and calendar window for non-admin users.
pub async fn personal_wrapped_available<S: BuildHasher>(
    state: &AppState,
    query: &HashMap<String, String, S>,
    principal: &Principal,
) -> Result<(), Response> {
    if principal.is_admin() {
        return Ok(());
    }
    let now = wrapped_now();
    let Ok(year) = wrapped_year_at(query, &now) else {
        return Err(json_error(StatusCode::BAD_REQUEST, "Année invalide."));
    };

    let sql = r#"SELECT "wrappedVisible", "wrappedPeriodEnabled", CAST("wrappedStartMonth" AS BIGINT), CAST("wrappedStartDay" AS BIGINT), CAST("wrappedEndMonth" AS BIGINT), CAST("wrappedEndDay" AS BIGINT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let row: Option<WrappedSettingsRow> = match &state.db {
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
    let Some((visible, period, sm, sd, em, ed)) = row else {
        return Err(json_error(
            StatusCode::NOT_FOUND,
            "Le Wrapped n’est pas disponible actuellement.",
        ));
    };

    let in_window = historical_wrapped_visible(
        &now,
        i32::try_from(sm).unwrap_or(12),
        i32::try_from(sd).unwrap_or(1),
        i32::try_from(em).unwrap_or(1),
        i32::try_from(ed).unwrap_or(31),
    );
    if !visible || (period && year == now.year() && !in_window) {
        return Err(json_error(
            StatusCode::NOT_FOUND,
            "Le Wrapped n’est pas disponible actuellement.",
        ));
    }
    Ok(())
}

/// Computes single-account Wrapped statistics with fresh library access checks.
///
/// Mirrors Go's `Handler.recoveredWrapped`.
pub async fn recovered_wrapped<S: BuildHasher>(
    state: &AppState,
    principal: Option<&Principal>,
    query: &HashMap<String, String, S>,
    target: WrappedTarget<'_>,
) -> Response {
    let mut scope = r#"p."userId"=? AND p."serverId"=?"#.to_owned();
    let mut args = vec![target.uid.to_owned(), target.server_id.to_owned()];

    if let Some(p) = principal
        && !p.is_admin()
    {
        let access = library_access_clause_fresh(state, Some(p), "m").await;
        if access.clause == "1=0" {
            return private_no_store(json_error(
                StatusCode::FORBIDDEN,
                "Droits Jellyfin invérifiables ou révoqués.",
            ));
        }
        scope.push_str(" AND (");
        scope.push_str(&access.clause);
        scope.push(')');
        args.extend(access.args);
    }

    private_no_store(
        wrapped_accounts(
            state,
            query,
            target,
            &SqlFilterClause {
                clause: scope,
                args,
            },
            None,
        )
        .await,
    )
}

/// Computes Wrapped statistics over one or more linked accounts scoped by `scope`.
///
/// Mirrors Go's `Handler.wrappedAccounts`.
pub async fn wrapped_accounts<S: BuildHasher>(
    state: &AppState,
    query: &HashMap<String, String, S>,
    target: WrappedTarget<'_>,
    scope: &SqlFilterClause,
    accounts: Option<Value>,
) -> Response {
    let Ok(year) = parse_wrapped_year(query) else {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    };
    let filter_type = query.get("type").map_or("", String::as_str);
    if !matches!(
        filter_type,
        "" | "general" | "Movies" | "TV" | "Music" | "Books"
    ) {
        return json_error(StatusCode::BAD_REQUEST, "Catégorie invalide.");
    }

    let tz = configured_timezone();
    let Some((start_utc, end_utc)) = year_utc_bounds(tz, year) else {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    };

    let (rows_res, years_res) = tokio::join!(
        fetch_wrapped_rows(&state.db, scope, start_utc, end_utc),
        fetch_wrapped_years(&state.db, scope),
    );
    let Ok(rows) = rows_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le Wrapped.",
        );
    };
    let Ok(available_years) = years_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les années.",
        );
    };

    let payload = build_wrapped_payload(
        &rows,
        tz,
        filter_type,
        year,
        &available_years,
        target,
        accounts.as_ref(),
    );
    json_response(StatusCode::OK, &payload)
}

fn year_utc_bounds(tz: Tz, year: i32) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let start_naive = NaiveDate::from_ymd_opt(year, 1, 1)?.and_hms_opt(0, 0, 0)?;
    let end_naive = NaiveDate::from_ymd_opt(year + 1, 1, 1)?.and_hms_opt(0, 0, 0)?;
    let start = tz
        .from_local_datetime(&start_naive)
        .earliest()?
        .with_timezone(&Utc);
    let end = tz
        .from_local_datetime(&end_naive)
        .earliest()?
        .with_timezone(&Utc);
    Some((start, end))
}

async fn fetch_wrapped_rows(
    db: &Database,
    scope: &SqlFilterClause,
    start_utc: DateTime<Utc>,
    end_utc: DateTime<Utc>,
) -> Result<Vec<WrappedRow>, sqlx::Error> {
    let driver = db.driver();
    let raw_sql = format!(
        r#"SELECT p."serverId", CAST(p."durationWatched" AS BIGINT), CAST(p."startedAt" AS TEXT), p."clientName", p."deviceName", m."id", m."jellyfinMediaId", m."title", m."type", {genres_sql}, m."artist", parent."id", parent."title", parent."type", grand."id", grand."title", grand."type"
 FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
 LEFT JOIN "Media" parent ON parent."id"=COALESCE((SELECT pm."id" FROM "Media" pm WHERE pm."serverId"=m."serverId" AND pm."id"=m."parentId"),(SELECT pm."id" FROM "Media" pm WHERE pm."serverId"=m."serverId" AND pm."jellyfinMediaId"=m."parentId"))
 LEFT JOIN "Media" grand ON grand."id"=COALESCE((SELECT gm."id" FROM "Media" gm WHERE gm."serverId"=parent."serverId" AND gm."id"=parent."parentId"),(SELECT gm."id" FROM "Media" gm WHERE gm."serverId"=parent."serverId" AND gm."jellyfinMediaId"=parent."parentId"))
 WHERE ({scope_clause}) AND p."startedAt">=? AND p."startedAt"<? AND {zapping} AND {excluded}"#,
        genres_sql = list_text(driver, r#"m."genres""#),
        scope_clause = scope.clause,
        zapping = zapping_clause("p"),
        excluded = excluded_libraries_clause(driver, "m"),
    );
    let sql = db.bind(&raw_sql);

    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query(sqlx::AssertSqlSafe(&*sql));
            for arg in &scope.args {
                q = q.bind(arg);
            }
            let rows = q
                .bind(start_utc.to_rfc3339_opts(SecondsFormat::Secs, true))
                .bind(end_utc.to_rfc3339_opts(SecondsFormat::Secs, true))
                .fetch_all(pool)
                .await?;
            rows.iter().map(scan_wrapped_sqlite).collect()
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query(sqlx::AssertSqlSafe(&*sql));
            for arg in &scope.args {
                q = q.bind(arg);
            }
            let rows = q.bind(start_utc).bind(end_utc).fetch_all(pool).await?;
            rows.iter().map(scan_wrapped_postgres).collect()
        }
    }
}

fn scan_wrapped_sqlite(r: &sqlx::sqlite::SqliteRow) -> Result<WrappedRow, sqlx::Error> {
    Ok(WrappedRow {
        server_id: r.try_get(0)?,
        duration: r.try_get(1)?,
        started: r.try_get(2)?,
        client: r.try_get(3)?,
        device: r.try_get(4)?,
        id: r.try_get(5)?,
        media_jid: r.try_get(6)?,
        title: r.try_get(7)?,
        kind: r.try_get(8)?,
        genres: r.try_get(9)?,
        artist: r.try_get(10)?,
        parent_id: r.try_get(11)?,
        parent_title: r.try_get(12)?,
        parent_kind: r.try_get(13)?,
        grand_id: r.try_get(14)?,
        grand_title: r.try_get(15)?,
        grand_kind: r.try_get(16)?,
    })
}

fn scan_wrapped_postgres(r: &sqlx::postgres::PgRow) -> Result<WrappedRow, sqlx::Error> {
    Ok(WrappedRow {
        server_id: r.try_get(0)?,
        duration: r.try_get(1)?,
        started: r.try_get(2)?,
        client: r.try_get(3)?,
        device: r.try_get(4)?,
        id: r.try_get(5)?,
        media_jid: r.try_get(6)?,
        title: r.try_get(7)?,
        kind: r.try_get(8)?,
        genres: r.try_get(9)?,
        artist: r.try_get(10)?,
        parent_id: r.try_get(11)?,
        parent_title: r.try_get(12)?,
        parent_kind: r.try_get(13)?,
        grand_id: r.try_get(14)?,
        grand_title: r.try_get(15)?,
        grand_kind: r.try_get(16)?,
    })
}

async fn fetch_wrapped_years(
    db: &Database,
    scope: &SqlFilterClause,
) -> Result<Vec<i32>, sqlx::Error> {
    let raw_sql = format!(
        r#"SELECT DISTINCT substr(CAST(p."startedAt" AS TEXT),1,4) FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE ({}) ORDER BY 1 DESC"#,
        scope.clause
    );
    let sql = db.bind(&raw_sql);
    let rows: Vec<String> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql));
            for arg in &scope.args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql));
            for arg in &scope.args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
    };

    let current_year = wrapped_now().year();
    let mut oldest = current_year;
    for raw in rows {
        if let Ok(y) = raw.parse::<i32>()
            && y < oldest
        {
            oldest = y;
        }
    }

    Ok((oldest..=current_year).rev().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_year_follows_the_configured_timezone() {
        // 2027-01-01T01:00Z is still 31 December 2026 in New York.
        let instant = Utc
            .with_ymd_and_hms(2027, 1, 1, 1, 0, 0)
            .single()
            .expect("valid date");
        let query: HashMap<String, String> = HashMap::new();
        let new_york = instant.with_timezone(&Tz::America__New_York);
        assert_eq!(wrapped_year_at(&query, &new_york), Ok(2026));
        assert_eq!(
            wrapped_year_at(&query, &instant.with_timezone(&Tz::UTC)),
            Ok(2027)
        );
    }
}
