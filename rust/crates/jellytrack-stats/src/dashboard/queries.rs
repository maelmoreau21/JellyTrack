//! SQL queries backing [`super::get_full_dashboard`].

use std::fmt::Write as _;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, parse_time};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, TimeBounds, analytics_conditions, bind_postgres_query,
    bind_sqlite_query, media_type_condition,
};
use crate::history::zapping_clause;
use crate::parity::date_comparison_clause;

use super::aggregate::{PlaybackRawRow, TitleRef, TitleTotal};

pub(super) async fn query_dashboard_totals(
    db: &Database,
    filter: &DashboardFilter,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> StatsResult<(i64, i64)> {
    let mut user_where = r#"WHERE "isActive"=TRUE"#.to_owned();
    let mut user_params = Vec::new();
    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            user_params.push(SqlParam::Text(sid.clone()));
        }
        let _ = write!(user_where, r#" AND "serverId" IN ({marks})"#);
    }
    let user_sql = db.bind(format!(r#"SELECT COUNT(*) FROM "User" {user_where}"#));

    let mut media_where = Vec::new();
    if !excluded_lib_clause.is_empty() {
        media_where.push(excluded_lib_clause.to_owned());
    }
    media_where.push(r#"m."isAvailable"=1"#.to_owned());
    media_where.extend(extra_clauses.iter().cloned());
    let mut media_params = extra_params.to_vec();
    if let Some(clause) = media_type_condition(&filter.media_type, "m") {
        media_where.push(clause);
    }
    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            media_params.push(SqlParam::Text(sid.clone()));
        }
        media_where.push(format!(r#"m."serverId" IN ({marks})"#));
    }
    let media_sql = db.bind(format!(
        r#"SELECT COUNT(*) FROM "Media" m WHERE {}"#,
        media_where.join(" AND ")
    ));

    let users = query_scalar_i64(db, &user_sql, &user_params)
        .await
        .unwrap_or(0);
    let media = query_scalar_i64(db, &media_sql, &media_params).await?;
    Ok((users, media))
}

/// Conditions selecting the plays of the period, shared by every query on them.
fn period_conditions(
    filter: &DashboardFilter,
    bounds: &TimeBounds,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> (Vec<String>, Vec<SqlParam>) {
    let mut where_clauses = Vec::new();
    let mut params = Vec::new();

    if !excluded_lib_clause.is_empty() {
        where_clauses.push(excluded_lib_clause.to_owned());
    }
    where_clauses.push(zapping_clause("p"));

    if let Some(start) = bounds.start {
        where_clauses.push(r#"p."startedAt" >= ?"#.to_owned());
        params.push(SqlParam::Timestamp(start.with_timezone(&Utc)));
    }
    if let Some(end) = bounds.end {
        where_clauses.push(r#"p."startedAt" < ?"#.to_owned());
        params.push(SqlParam::Timestamp(end.with_timezone(&Utc)));
    }
    where_clauses.extend(extra_clauses.iter().cloned());
    params.extend(extra_params.iter().cloned());

    append_dashboard_media_type_clause(&filter.media_type, &mut where_clauses);

    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            params.push(SqlParam::Text(sid.clone()));
        }
        where_clauses.push(format!(r#"p."serverId" IN ({marks})"#));
    }
    (where_clauses, params)
}

fn build_dashboard_history_query(
    db: &Database,
    filter: &DashboardFilter,
    bounds: &TimeBounds,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> (String, Vec<SqlParam>) {
    let (where_clauses, params) = period_conditions(
        filter,
        bounds,
        excluded_lib_clause,
        extra_clauses,
        extra_params,
    );

    let raw_sql = format!(
        r#"
        SELECT CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), COALESCE(p."playMethod", 'DirectPlay'),
               COALESCE(p."clientName", '?'), COALESCE(p."userId", ''),
               COALESCE(u."username", ''), COALESCE(u."jellyfinUserId", ''),
               COALESCE(m."type", 'Unknown')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        LEFT JOIN "User" u ON u."id" = p."userId" AND u."serverId"=p."serverId"
        WHERE {}
        ORDER BY p."startedAt" ASC
        "#,
        where_clauses.join(" AND ")
    );
    (db.bind(raw_sql).into_owned(), params)
}

/// Plays of the period, one by one and summed by title.
pub(super) async fn fetch_period_plays(
    db: &Database,
    filter: &DashboardFilter,
    bounds: &TimeBounds,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
    tz: Tz,
) -> StatsResult<(Vec<PlaybackRawRow>, Vec<TitleTotal>)> {
    let history = fetch_dashboard_history(
        db,
        filter,
        bounds,
        excluded_lib_clause,
        extra_clauses,
        extra_params,
        tz,
    )
    .await?;
    let titles = fetch_title_totals(
        db,
        filter,
        bounds,
        excluded_lib_clause,
        extra_clauses,
        extra_params,
    )
    .await?;
    Ok((history, titles))
}

async fn fetch_dashboard_history(
    db: &Database,
    filter: &DashboardFilter,
    bounds: &TimeBounds,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
    tz: Tz,
) -> StatsResult<Vec<PlaybackRawRow>> {
    let (sql, params) = build_dashboard_history_query(
        db,
        filter,
        bounds,
        excluded_lib_clause,
        extra_clauses,
        extra_params,
    );

    let parse_row = |started_str: String,
                     duration_watched: i64,
                     play_method: String,
                     client_name: String,
                     user_id: String,
                     username: String,
                     jellyfin_user_id: String,
                     media_type: String|
     -> Option<PlaybackRawRow> {
        let started_utc = parse_time(&started_str).ok()?;
        Some(PlaybackRawRow {
            started_at: started_utc.with_timezone(&tz),
            duration_watched,
            play_method,
            client_name,
            user_id,
            username,
            jellyfin_user_id,
            media_type,
        })
    };

    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), &params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard playback history", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    parse_row(
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                        r.try_get(4).ok()?,
                        r.try_get(5).ok()?,
                        r.try_get(6).ok()?,
                        r.try_get(7).ok()?,
                    )
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), &params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard playback history", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    parse_row(
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                        r.try_get(4).ok()?,
                        r.try_get(5).ok()?,
                        r.try_get(6).ok()?,
                        r.try_get(7).ok()?,
                    )
                })
                .collect())
        }
    }
}

/// Viewing time of every title played in the period, with the season and the
/// series (or the album) it belongs to. Plays are summed before the parents are
/// looked up: a long history holds far more plays than titles.
async fn fetch_title_totals(
    db: &Database,
    filter: &DashboardFilter,
    bounds: &TimeBounds,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> StatsResult<Vec<TitleTotal>> {
    let (where_clauses, params) = period_conditions(
        filter,
        bounds,
        excluded_lib_clause,
        extra_clauses,
        extra_params,
    );
    let parent_of = |child: &str| {
        format!(
            r#"COALESCE((SELECT "id" FROM "Media" WHERE "serverId"={child}."serverId" AND "id"={child}."parentId"),(SELECT "id" FROM "Media" WHERE "serverId"={child}."serverId" AND "jellyfinMediaId"={child}."parentId"))"#
        )
    };
    let columns = |table: &str| {
        format!(
            r#"COALESCE({table}."id",''), COALESCE({table}."jellyfinMediaId",''), COALESCE({table}."title",''), COALESCE({table}."type",'')"#
        )
    };
    let sql = db.bind(format!(
        r#"
        SELECT t.seconds, t.plays, played."serverId", {own}, {parent}, {grandparent}
        FROM (
            SELECT p."mediaId" AS media_id, CAST(COALESCE(SUM(p."durationWatched"), 0) AS BIGINT) AS seconds, COUNT(*) AS plays
            FROM "PlaybackHistory" p
            JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
            WHERE {conditions}
            GROUP BY p."mediaId"
        ) t
        JOIN "Media" played ON played."id" = t.media_id
        LEFT JOIN "Media" parent ON parent."id"={parent_id}
        LEFT JOIN "Media" grandparent ON grandparent."id"={grandparent_id}
        "#,
        own = columns("played"),
        parent = columns("parent"),
        grandparent = columns("grandparent"),
        conditions = where_clauses.join(" AND "),
        parent_id = parent_of("played"),
        grandparent_id = parent_of("parent"),
    ));

    macro_rules! read_row {
        ($row:expr) => {{
            let title = |first: usize| -> Result<TitleRef, sqlx::Error> {
                Ok(TitleRef {
                    id: $row.try_get(first)?,
                    jellyfin_media_id: $row.try_get(first + 1)?,
                    title: $row.try_get(first + 2)?,
                    media_type: $row.try_get(first + 3)?,
                })
            };
            Ok(TitleTotal {
                seconds: $row.try_get(0)?,
                plays: $row.try_get(1)?,
                server_id: $row.try_get(2)?,
                media: title(3)?,
                parent: title(7)?,
                grandparent: title(11)?,
            })
        }};
    }
    let totals: Result<Vec<TitleTotal>, sqlx::Error> = match db {
        Database::Sqlite(pool) => {
            bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), &params)
                .fetch_all(pool)
                .await
                .and_then(|rows| rows.iter().map(|row| read_row!(row)).collect())
        }
        Database::Postgres(pool) => {
            bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), &params)
                .fetch_all(pool)
                .await
                .and_then(|rows| rows.iter().map(|row| read_row!(row)).collect())
        }
    };
    totals.map_err(|e| StatsError::sql("query most watched titles", e))
}

fn append_dashboard_media_type_clause(media_type: &str, clauses: &mut Vec<String>) {
    match media_type.to_ascii_lowercase().as_str() {
        "movie" => clauses.push(r#"m."type" = 'Movie'"#.to_owned()),
        "series" => clauses.push(r#"m."type" IN ('Series', 'Episode', 'Season')"#.to_owned()),
        "audio" | "music" => {
            clauses.push(r#"m."type" IN ('Audio', 'Track', 'MusicAlbum')"#.to_owned());
        }
        "book" => clauses.push(r#"m."type" IN ('Book', 'AudioBook')"#.to_owned()),
        _ => {}
    }
}

pub(super) async fn query_previous_period(
    db: &Database,
    filter: &DashboardFilter,
    bounds: Option<(DateTime<Tz>, DateTime<Tz>)>,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> StatsResult<(i64, i64, i64)> {
    let Some((prev_start, prev_end)) = bounds else {
        return Ok((0, 0, 0));
    };
    let mut prev_where = Vec::new();
    if !excluded_lib_clause.is_empty() {
        prev_where.push(excluded_lib_clause.to_owned());
    }
    prev_where.push(zapping_clause("p"));
    prev_where.push(r#"p."startedAt" >= ?"#.to_owned());
    prev_where.push(r#"p."startedAt" < ?"#.to_owned());

    let mut prev_params = vec![
        SqlParam::Timestamp(prev_start.with_timezone(&Utc)),
        SqlParam::Timestamp(prev_end.with_timezone(&Utc)),
    ];
    prev_where.extend(extra_clauses.iter().cloned());
    prev_params.extend(extra_params.iter().cloned());
    append_dashboard_media_type_clause(&filter.media_type, &mut prev_where);

    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            prev_params.push(SqlParam::Text(sid.clone()));
        }
        prev_where.push(format!(r#"p."serverId" IN ({marks})"#));
    }

    let sql = db.bind(format!(
        r#"
        SELECT COUNT(*), CAST(COALESCE(SUM(p."durationWatched"), 0) AS BIGINT), COUNT(DISTINCT p."userId")
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        WHERE {}
        "#,
        prev_where.join(" AND ")
    ));

    Ok(query_triple_i64(db, &sql, &prev_params)
        .await
        .unwrap_or((0, 0, 0)))
}

pub(super) async fn query_today_stats(
    db: &Database,
    filter: &DashboardFilter,
    now: DateTime<Tz>,
    excluded_lib_clause: &str,
) -> StatsResult<(i64, i64, i64)> {
    let driver = db.driver();
    let mut today_scope = filter.clone();
    "custom".clone_into(&mut today_scope.time_range);
    let today_str = now.format("%Y-%m-%d").to_string();
    today_scope.from.clone_from(&today_str);
    today_scope.to = today_str;

    let mut cond = analytics_conditions(&today_scope, now)?;
    if driver == DatabaseDriver::Sqlite {
        for clause in &mut cond.clauses {
            if clause == r#"p."startedAt" >= ?"# {
                *clause = date_comparison_clause(driver, r#"p."startedAt""#, ">=");
            } else if clause == r#"p."startedAt" < ?"# {
                *clause = date_comparison_clause(driver, r#"p."startedAt""#, "<");
            }
        }
    }
    if !excluded_lib_clause.is_empty() {
        cond.clauses.push(excluded_lib_clause.to_owned());
    }
    cond.clauses.push(zapping_clause("p"));

    let sql = db.bind(format!(
        r#"
        SELECT COUNT(*), CAST(COALESCE(SUM(p."durationWatched"), 0) AS BIGINT), COUNT(DISTINCT p."userId")
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        WHERE {}
        "#,
        cond.clauses.join(" AND ")
    ));
    query_triple_i64(db, &sql, &cond.params).await
}

async fn query_scalar_i64(db: &Database, sql: &str, params: &[SqlParam]) -> StatsResult<i64> {
    match db {
        Database::Sqlite(pool) => {
            let row = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query scalar count", e))?;
            row.try_get(0)
                .map_err(|e| StatsError::sql("scan scalar count", e))
        }
        Database::Postgres(pool) => {
            let row = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query scalar count", e))?;
            row.try_get(0)
                .map_err(|e| StatsError::sql("scan scalar count", e))
        }
    }
}

async fn query_triple_i64(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<(i64, i64, i64)> {
    match db {
        Database::Sqlite(pool) => {
            let row = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard period aggregate", e))?;
            Ok((
                row.try_get(0).unwrap_or(0),
                row.try_get(1).unwrap_or(0),
                row.try_get(2).unwrap_or(0),
            ))
        }
        Database::Postgres(pool) => {
            let row = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard period aggregate", e))?;
            Ok((
                row.try_get(0).unwrap_or(0),
                row.try_get(1).unwrap_or(0),
                row.try_get(2).unwrap_or(0),
            ))
        }
    }
}
