//! Monthly newsletter summary handler (`GET /api/newsletter`).
//!
//! Mirrors Go's `internal/api/analytics_recovery.go` newsletter endpoint.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use jellytrack_auth::AuthenticatedPrincipal;
use jellytrack_db::{Database, format_utc};
use jellytrack_stats::zapping_clause;
use serde_json::{Value, json};

use crate::library_access::library_access_clause_fresh;
use crate::newsletter_access::newsletter_permissions;
use crate::responses::{excluded_libraries_clause, json_error, json_response};
use crate::state::AppState;

/// `GET /api/newsletter`: administrators, and standard users when the
/// `newsletterAccess` setting allows it.
pub async fn newsletter_handler(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    if !newsletter_permissions(&state.db, &principal).await.view {
        return json_error(
            StatusCode::FORBIDDEN,
            "Récapitulatif réservé aux administrateurs.",
        );
    }
    let now = Utc::now();
    let from_dt = now - Duration::days(30);
    let from_str = format_utc(from_dt);
    // Standard users only see their own server and authorized libraries.
    let access = library_access_clause_fresh(&state, Some(&principal), "m").await;
    let scope = Scope {
        since: from_dt,
        clause: format!(
            r#"p."startedAt">=? AND {} AND {} AND ({})"#,
            zapping_clause("p"),
            excluded_libraries_clause(state.driver(), "m"),
            access.clause
        ),
        args: access.args,
    };
    // Other people's names and watch time stay with administrators.
    let users_fut = async {
        if principal.is_admin() {
            query_newsletter_users(&state.db, &scope).await
        } else {
            Ok(Vec::new())
        }
    };

    let (totals_res, media_res, users_res) = tokio::join!(
        query_newsletter_totals(&state.db, &scope),
        query_newsletter_media(&state.db, &scope),
        users_fut,
    );

    let Ok((duration, plays)) = totals_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la newsletter.",
        );
    };
    let Ok(media) = media_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les médias de la newsletter.",
        );
    };
    let Ok(users) = users_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les spectateurs de la newsletter.",
        );
    };

    #[allow(clippy::cast_precision_loss)]
    let total_hours = duration as f64 / 3600.0;
    let date_range = format!(
        "{} - {}",
        from_dt.format("%d %b %Y"),
        now.format("%d %b %Y")
    );

    json_response(
        StatusCode::OK,
        &json!({
            "totalPlays": plays,
            "totalDuration": duration,
            "totalHours": total_hours,
            "topMedia": media,
            "topUsers": users,
            "startDate": from_str,
            "endDate": now.to_rfc3339_opts(SecondsFormat::Secs, true),
            "dateRange": date_range,
        }),
    )
}

/// Plays counted in one caller's recap.
struct Scope {
    since: DateTime<Utc>,
    /// SQL predicate over `p` (plays) and `m` (media); its first `?` is `since`.
    clause: String,
    args: Vec<String>,
}

async fn query_newsletter_totals(db: &Database, scope: &Scope) -> Result<(i64, i64), sqlx::Error> {
    let sql = db.bind(format!(
        r#"SELECT CAST(COALESCE(SUM(p."durationWatched"),0) AS BIGINT), COUNT(*) FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {}"#,
        scope.clause
    ));
    match db {
        Database::Sqlite(pool) => {
            let mut query =
                sqlx::query_as(sqlx::AssertSqlSafe(&*sql)).bind(format_utc(scope.since));
            for arg in &scope.args {
                query = query.bind(arg);
            }
            query.fetch_one(pool).await
        }
        Database::Postgres(pool) => {
            let mut query = sqlx::query_as(sqlx::AssertSqlSafe(&*sql)).bind(scope.since);
            for arg in &scope.args {
                query = query.bind(arg);
            }
            query.fetch_one(pool).await
        }
    }
}

async fn query_newsletter_media(db: &Database, scope: &Scope) -> Result<Vec<Value>, sqlx::Error> {
    let sql = db.bind(format!(
        r#"SELECT m."id", m."serverId", m."title", m."type", m."jellyfinMediaId", CAST(COALESCE(SUM(p."durationWatched"),0) AS DOUBLE PRECISION)/3600.0 AS "hours", COUNT(*) AS "plays" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {} GROUP BY m."id",m."serverId",m."title",m."type",m."jellyfinMediaId" ORDER BY SUM(p."durationWatched") DESC, m."id" LIMIT 5"#,
        scope.clause
    ));

    let rows: Vec<(String, String, String, String, String, f64, i64)> = match db {
        Database::Sqlite(pool) => {
            let mut query =
                sqlx::query_as(sqlx::AssertSqlSafe(&*sql)).bind(format_utc(scope.since));
            for arg in &scope.args {
                query = query.bind(arg);
            }
            query.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut query = sqlx::query_as(sqlx::AssertSqlSafe(&*sql)).bind(scope.since);
            for arg in &scope.args {
                query = query.bind(arg);
            }
            query.fetch_all(pool).await?
        }
    };

    Ok(rows
        .into_iter()
        .map(|(id, server_id, title, media_type, jid, hours, plays)| {
            json!({
                "id": id,
                "serverId": server_id,
                "title": title,
                "type": media_type,
                "jellyfinMediaId": jid,
                "hours": hours,
                "plays": plays,
            })
        })
        .collect())
}

async fn query_newsletter_users(db: &Database, scope: &Scope) -> Result<Vec<Value>, sqlx::Error> {
    let sql = db.bind(format!(
        r#"SELECT u."id", u."serverId", u."username", u."jellyfinUserId", CAST(COALESCE(SUM(p."durationWatched"),0) AS DOUBLE PRECISION)/3600.0 AS "hours", COUNT(*) AS "plays" FROM "PlaybackHistory" p JOIN "User" u ON u."id"=p."userId" AND u."serverId"=p."serverId" LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {} GROUP BY u."id",u."serverId",u."username",u."jellyfinUserId" ORDER BY SUM(p."durationWatched") DESC, u."id" LIMIT 5"#,
        scope.clause
    ));

    let rows: Vec<(String, String, String, String, f64, i64)> = match db {
        Database::Sqlite(pool) => {
            let mut query =
                sqlx::query_as(sqlx::AssertSqlSafe(&*sql)).bind(format_utc(scope.since));
            for arg in &scope.args {
                query = query.bind(arg);
            }
            query.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut query = sqlx::query_as(sqlx::AssertSqlSafe(&*sql)).bind(scope.since);
            for arg in &scope.args {
                query = query.bind(arg);
            }
            query.fetch_all(pool).await?
        }
    };

    Ok(rows
        .into_iter()
        .map(|(id, server_id, username, jid, hours, plays)| {
            json!({
                "id": id,
                "serverId": server_id,
                "username": username,
                "jellyfinUserId": jid,
                "hours": hours,
                "plays": plays,
            })
        })
        .collect())
}
