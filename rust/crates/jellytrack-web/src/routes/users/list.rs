//! HTTP handler for `GET /api/users` (admin-only paginated user directory).
//!
//! Mirrors Go's `internal/api/user_handlers.go` (`listUsers`).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_db::{Database, api_time};
use serde_json::{Value, json};

use crate::filters::get_server_scope;
use crate::responses::{json_error, json_response, page, query_map};
use crate::state::AppState;

type UsersAggregateRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<String>,
    Option<String>,
);

type UsersBasicRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
);

/// `GET /api/users` (admin-only): paginated list of users with aggregated viewing stats.
pub async fn list_users(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let query = query_map(&uri);
    let (limit, offset) = page(&query);
    let limit = limit.min(200);

    let servers = get_server_scope(&headers, &query);
    let where_clause = if servers.is_empty() {
        String::new()
    } else {
        let marks = vec!["?"; servers.len()].join(",");
        format!(r#" WHERE u."serverId" IN ({marks})"#)
    };

    let (total_res, rows_res) = tokio::join!(
        fetch_users_total(&state.db, &where_clause, &servers),
        fetch_users_aggregate(&state.db, &where_clause, &servers, limit, offset),
    );
    let Ok(total) = total_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les utilisateurs.",
        );
    };

    let out: Vec<Value> = if let Ok(rows) = rows_res {
        rows.into_iter().map(format_aggregate_row).collect()
    } else {
        let Ok(basic_rows) =
            fetch_users_basic(&state.db, &where_clause, &servers, limit, offset).await
        else {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger les utilisateurs.",
            );
        };
        basic_rows.into_iter().map(format_basic_row).collect()
    };

    json_response(
        StatusCode::OK,
        &json!({
            "items": out,
            "users": out,
            "total": total,
            "limit": limit,
            "offset": offset,
        }),
    )
}

async fn fetch_users_total(
    db: &Database,
    where_clause: &str,
    servers: &[String],
) -> Result<i64, sqlx::Error> {
    let sql = db.bind(format!(r#"SELECT COUNT(*) FROM "User" u{where_clause}"#));
    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql));
            for sid in servers {
                q = q.bind(sid);
            }
            q.fetch_one(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql));
            for sid in servers {
                q = q.bind(sid);
            }
            q.fetch_one(pool).await
        }
    }
}

async fn fetch_users_aggregate(
    db: &Database,
    where_clause: &str,
    servers: &[String],
    limit: i64,
    offset: i64,
) -> Result<Vec<UsersAggregateRow>, sqlx::Error> {
    let agg_raw = format!(
        r#"
		SELECT x."id", x."username", x."jellyfinUserId", CAST(x."lastActive" AS TEXT), x."server", x."serverId",
		       CAST(x."totalSeconds" AS BIGINT), CAST(x."sessionsCount" AS BIGINT), CAST(x."transcodes" AS BIGINT), CAST(x."directPlays" AS BIGINT),
		       (SELECT p2."clientName" FROM "PlaybackHistory" p2 WHERE p2."userId"=x."id" AND p2."durationWatched">=60 AND p2."clientName" IS NOT NULL AND p2."clientName"<>'' GROUP BY p2."clientName" ORDER BY COUNT(*) DESC, LOWER(p2."clientName") ASC LIMIT 1) AS "favoriteClient",
		       CAST((SELECT MAX(CASE WHEN p3."endedAt">p3."startedAt" THEN p3."endedAt" ELSE p3."startedAt" END) FROM "PlaybackHistory" p3 WHERE p3."userId"=x."id") AS TEXT) AS "latestHistoryDate"
		FROM (
		SELECT u."id", u."username", u."jellyfinUserId", u."lastActive", s."name" AS "server", u."serverId",
		       COALESCE(a."totalSeconds", 0) AS "totalSeconds",
		       COALESCE(a."sessionsCount", 0) AS "sessionsCount",
		       COALESCE(a."transcodes", 0) AS "transcodes",
		       COALESCE(a."directPlays", 0) AS "directPlays"
		FROM "User" u
		LEFT JOIN "Server" s ON s."id"=u."serverId"
		LEFT JOIN (
		SELECT p."userId", p."serverId", SUM(p."durationWatched") AS "totalSeconds", COUNT(*) AS "sessionsCount",
		       SUM(CASE WHEN LOWER(COALESCE(p."playMethod",'')) LIKE '%transcode%' THEN 1 ELSE 0 END) AS "transcodes",
		       SUM(CASE WHEN LOWER(COALESCE(p."playMethod",'')) NOT LIKE '%transcode%' THEN 1 ELSE 0 END) AS "directPlays"
		FROM "PlaybackHistory" p WHERE p."durationWatched">=60
		GROUP BY p."userId", p."serverId"
		) a ON a."userId"=u."id" AND a."serverId"=u."serverId"{where_clause}
		ORDER BY "totalSeconds" DESC, LOWER(u."username") ASC
		LIMIT ? OFFSET ?
		) x
		ORDER BY x."totalSeconds" DESC, LOWER(x."username") ASC
	"#
    );
    let agg_sql = db.bind(&agg_raw);

    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*agg_sql));
            for sid in servers {
                q = q.bind(sid);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*agg_sql));
            for sid in servers {
                q = q.bind(sid);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await
        }
    }
}

async fn fetch_users_basic(
    db: &Database,
    where_clause: &str,
    servers: &[String],
    limit: i64,
    offset: i64,
) -> Result<Vec<UsersBasicRow>, sqlx::Error> {
    let basic_raw = format!(
        r#"SELECT u."id", u."username", u."jellyfinUserId", CAST(u."lastActive" AS TEXT), s."name", u."serverId" FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId"{where_clause} ORDER BY LOWER(u."username") LIMIT ? OFFSET ?"#
    );
    let basic_sql = db.bind(&basic_raw);

    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*basic_sql));
            for sid in servers {
                q = q.bind(sid);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*basic_sql));
            for sid in servers {
                q = q.bind(sid);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await
        }
    }
}

fn format_aggregate_row(row: UsersAggregateRow) -> Value {
    let (
        id,
        name,
        jid,
        active,
        server,
        server_id,
        total_sec,
        sess_count,
        tc_count,
        dp_count,
        fav_client,
        latest_history,
    ) = row;
    let total_streams = tc_count + dp_count;
    let ratio = if total_streams > 0 {
        round_i64(to_f64(tc_count) * 100.0 / to_f64(total_streams))
    } else {
        0
    };

    let mut eff_last_active = String::new();
    if sess_count > 0
        && let Some(a) = active
    {
        eff_last_active = a;
    }
    if sess_count > 0
        && let Some(lh) = latest_history
        && !lh.is_empty()
    {
        eff_last_active = lh;
    }

    let client_name = fav_client
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Inconnu".to_owned());
    let last_active_val = if eff_last_active.is_empty() {
        Value::Null
    } else {
        Value::String(api_time(eff_last_active))
    };
    let total_hours = ((to_f64(total_sec) / 3600.0) * 10.0).round() / 10.0;

    json!({
        "id": id,
        "username": name,
        "jellyfinUserId": jid,
        "totalHours": total_hours,
        "sessionsCount": sess_count,
        "lastActive": last_active_val,
        "favoriteClient": client_name,
        "transcodeCount": tc_count,
        "directPlayCount": dp_count,
        "transcodeRatio": ratio,
        "server": server,
        "serverId": server_id,
    })
}

fn format_basic_row((id, name, jid, _active, server, server_id): UsersBasicRow) -> Value {
    json!({
        "id": id,
        "username": name,
        "jellyfinUserId": jid,
        "lastActive": Value::Null,
        "server": server,
        "serverId": server_id,
        "totalHours": 0.0,
        "sessionsCount": 0,
        "favoriteClient": "Inconnu",
        "transcodeCount": 0,
        "directPlayCount": 0,
        "transcodeRatio": 0,
    })
}

#[allow(clippy::cast_precision_loss)]
fn to_f64(value: i64) -> f64 {
    value as f64
}

#[allow(clippy::cast_possible_truncation)]
fn round_i64(value: f64) -> i64 {
    value.round() as i64
}
