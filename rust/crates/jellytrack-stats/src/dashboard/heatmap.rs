//! Queries over the whole history, whatever the selected period: plays per day, time per month.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Offset};
use chrono_tz::Tz;
use jellytrack_db::Database;
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
};
use crate::history::zapping_clause;
use crate::parity::heatmap_bucket_expr;

use super::types::{DashboardYearlyHeatmap, HeatmapDayPoint};

/// Plays per day, and seconds watched per `(year, month0)`.
pub(super) async fn query_yearly_heatmap(
    db: &Database,
    filter: &DashboardFilter,
    now: DateTime<Tz>,
    excluded_lib_clause: &str,
) -> StatsResult<(DashboardYearlyHeatmap, BTreeMap<(i32, u32), i64>)> {
    let tz = now.timezone();
    let mut heatmap_filter = filter.clone();
    "all".clone_into(&mut heatmap_filter.time_range);
    heatmap_filter.from.clear();
    heatmap_filter.to.clear();

    let mut cond = analytics_conditions(&heatmap_filter, now)?;
    cond.clauses.push(zapping_clause("p"));
    if !excluded_lib_clause.is_empty() {
        cond.clauses.push(excluded_lib_clause.to_owned());
    }

    let offset_secs = now.offset().fix().local_minus_utc();
    let precision = if offset_secs % 3600 != 0 { 16 } else { 13 };
    let bucket_expr = heatmap_bucket_expr(r#"p."startedAt""#, precision);

    let raw_sql = format!(
        r#"
        SELECT {bucket_expr} AS dt,
               CASE WHEN m."type"='Movie' THEN 'Movie'
                    WHEN m."type" IN ('Series','Season','Episode') THEN 'Series'
                    WHEN m."type" IN ('Audio','Track','MusicAlbum') THEN 'Audio'
                    WHEN m."type" IN ('Book','AudioBook') THEN 'Book'
                    ELSE COALESCE(m."type", 'Unknown') END AS lib,
               COUNT(*),
               CAST(COALESCE(SUM(p."durationWatched"), 0) AS BIGINT)
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        WHERE {}
        GROUP BY dt, lib
        "#,
        cond.clauses.join(" AND ")
    );
    let sql = db.bind(&raw_sql);

    let mut heatmap_by_type: BTreeMap<String, HashMap<NaiveDate, i64>> = BTreeMap::new();
    let mut total_by_date: HashMap<NaiveDate, i64> = HashMap::new();
    let mut year_set: HashSet<i32> = HashSet::new();
    let mut seconds_by_month = BTreeMap::new();
    let mut lib_type_set: HashSet<String> = HashSet::new();

    if let Ok(rows) = fetch_heatmap_rows(db, &sql, &cond.params).await {
        for (dt_raw, lib, cnt, seconds) in rows {
            if dt_raw.len() < precision {
                continue;
            }
            let normalized = dt_raw.replacen('T', " ", 1);
            let full_str = if precision == 13 {
                format!("{normalized}:00:00")
            } else {
                format!("{normalized}:00")
            };
            let Ok(naive) = NaiveDateTime::parse_from_str(&full_str, "%Y-%m-%d %H:%M:%S") else {
                continue;
            };
            let local_date = naive.and_utc().with_timezone(&tz).date_naive();
            year_set.insert(local_date.year());
            *seconds_by_month
                .entry((local_date.year(), local_date.month0()))
                .or_insert(0) += seconds;
            if !lib_type_set.contains(&lib) {
                lib_type_set.insert(lib.clone());
            }

            if let Some(date_map) = heatmap_by_type.get_mut(&lib) {
                *date_map.entry(local_date).or_insert(0) += cnt;
            } else {
                let mut m = HashMap::new();
                m.insert(local_date, cnt);
                heatmap_by_type.insert(lib, m);
            }
            *total_by_date.entry(local_date).or_insert(0) += cnt;
        }
    }
    heatmap_by_type.insert("_total".to_owned(), total_by_date);

    let mut available_years: Vec<i32> = year_set.into_iter().collect();
    if available_years.is_empty() {
        available_years.push(now.year());
    }
    available_years.sort_unstable_by(|a, b| b.cmp(a));

    let mut library_types: Vec<String> = lib_type_set.into_iter().collect();
    library_types.sort();

    let data_by_type = heatmap_by_type
        .into_iter()
        .map(|(lib, by_date)| (lib, to_day_points(by_date)))
        .collect();

    let heatmap = DashboardYearlyHeatmap {
        data_by_type,
        available_years,
        library_types,
    };
    Ok((heatmap, seconds_by_month))
}

fn to_day_points(by_date: HashMap<NaiveDate, i64>) -> Vec<HeatmapDayPoint> {
    let mut pairs: Vec<(NaiveDate, i64)> = by_date.into_iter().collect();
    pairs.sort_unstable_by_key(|(date, _)| *date);
    pairs
        .into_iter()
        .map(|(date, count)| HeatmapDayPoint {
            date: date.format("%Y-%m-%d").to_string(),
            count,
            level: match count {
                11.. => 4,
                6..=10 => 3,
                3..=5 => 2,
                1..=2 => 1,
                _ => 0,
            },
        })
        .collect()
}

async fn fetch_heatmap_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<(String, String, i64, i64)>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query yearly heatmap", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some((
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                    ))
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query yearly heatmap", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some((
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                    ))
                })
                .collect())
        }
    }
}
