//! Media catalog, binge-watching, and smart taste analysis (`GET /api/stats/analysis`).

use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Duration, Utc};
use jellytrack_auth::AdminPrincipal;
use jellytrack_db::{Database, format_utc, list_text, parse_time};
use jellytrack_stats::filter::DashboardFilter;
use jellytrack_stats::{get_detailed_deep_insights, round_decimals};
use serde::Serialize;
use serde_json::{Value, json};

use crate::responses::{excluded_libraries_clause, json_error, json_response, parse_string_list};
use crate::state::AppState;

#[derive(Debug, Serialize)]
struct LibItem {
    name: String,
    count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BingeSeriesItem {
    series_title: String,
    total_binge_sessions: usize,
    avg_episodes_per_session: f64,
    max_episodes_in_single_run: usize,
    total_hours_bunged: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GenreBreakdown {
    name: String,
    total_hours: f64,
    percentage: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AcquisitionSuggestion {
    category: &'static str,
    title: String,
    reason: String,
    score_percent: i32,
    badge: String,
}

struct MediaCatalogSummary {
    total_media: usize,
    unique_genres: usize,
    avg_minutes: i64,
    res_4k: usize,
    res_1440p: usize,
    res_1080p: usize,
    res_720p: usize,
    res_sd: usize,
    top_libraries: Vec<LibItem>,
}

/// `GET /api/stats/analysis` (admin-protected).
pub async fn analysis_stats_handler(
    State(state): State<AppState>,
    _admin: AdminPrincipal,
) -> Response {
    let since_30 = Utc::now() - Duration::days(30);
    let deep_filter = DashboardFilter {
        days: 30,
        ..Default::default()
    };

    // Two sequential lanes: these scans must leave pool connections to other requests.
    let ((catalog_res, binge), ((top_genres, suggestions), deep_res)) = tokio::join!(
        async {
            (
                query_media_catalog_summary(&state.db).await,
                query_binge_summary(&state.db, since_30).await,
            )
        },
        async {
            (
                query_taste_summary(&state.db, since_30).await,
                get_detailed_deep_insights(&state.db, &deep_filter).await,
            )
        },
    );

    let Ok(catalog) = catalog_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur lors de l'analyse des médias.",
        );
    };

    let (top_directors, top_actors, top_studios) = deep_res.ok().map_or_else(
        || (Vec::new(), Vec::new(), Vec::new()),
        |d| (d.top_directors, d.top_actors, d.top_studios),
    );

    json_response(
        StatusCode::OK,
        &json!({
            "content": {
                "totalMedia": catalog.total_media,
                "uniqueGenres": catalog.unique_genres,
                "avgDurationMinutes": catalog.avg_minutes,
            },
            "resolutions": {
                "res4K": catalog.res_4k,
                "res1440p": catalog.res_1440p,
                "res1080p": catalog.res_1080p,
                "res720p": catalog.res_720p,
                "resSD": catalog.res_sd,
            },
            "topLibraries": catalog.top_libraries,
            "binge": binge,
            "smartInsights": {
                "acquisitionSuggestions": suggestions,
                "topGenres": top_genres,
            },
            "deep": {
                "topDirectors": top_directors,
                "topActors": top_actors,
                "topStudios": top_studios,
            },
        }),
    )
}

async fn query_media_catalog_summary(db: &Database) -> Result<MediaCatalogSummary, sqlx::Error> {
    let driver = db.driver();
    let excluded = excluded_libraries_clause(driver, "m");
    let raw_sql = format!(
        r#"SELECT COALESCE(m."type",''), COALESCE(m."resolution",''), COALESCE(m."durationMs",0), COALESCE(m."libraryName",'Uncategorized'), {} FROM "Media" m WHERE {excluded}"#,
        list_text(driver, r#"m."genres""#),
    );
    let sql = db.bind(&raw_sql);

    let rows: Vec<(String, String, i64, String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .fetch_all(pool)
                .await?
        }
    };

    let mut total_media = 0_usize;
    let mut unique_genres: HashSet<String> = HashSet::new();
    let mut duration_sum = 0_i64;
    let mut duration_count = 0_i64;
    let (mut res_4k, mut res_1440p, mut res_1080p, mut res_720p, mut res_sd) = (0, 0, 0, 0, 0);
    let mut library_counts: HashMap<String, usize> = HashMap::new();

    for (m_type, res, dur, lib, genres_raw) in rows {
        if matches!(m_type.as_str(), "Movie" | "Series" | "MusicAlbum") {
            total_media += 1;
        }
        for genre in parse_string_list(&genres_raw) {
            if !genre.is_empty() {
                unique_genres.insert(genre);
            }
        }
        if dur > 0 {
            duration_sum += dur;
            duration_count += 1;
        }
        if !lib.is_empty() {
            if let Some(cnt) = library_counts.get_mut(&lib) {
                *cnt += 1;
            } else {
                library_counts.insert(lib, 1);
            }
        }
        if matches!(m_type.as_str(), "Movie" | "Series" | "Episode") {
            let r_low = res.to_ascii_lowercase();
            if r_low.contains("4k") || r_low.contains("2160") || r_low.contains("uhd") {
                res_4k += 1;
            } else if r_low.contains("1440") || r_low.contains("2k") || r_low.contains("qhd") {
                res_1440p += 1;
            } else if r_low.contains("1080") || r_low.contains("fhd") {
                res_1080p += 1;
            } else if r_low.contains("720") || r_low.contains("hd") {
                res_720p += 1;
            } else if !r_low.is_empty() && r_low != "unknown" {
                res_sd += 1;
            }
        }
    }

    let avg_minutes = if duration_count > 0 {
        (duration_sum / duration_count) / 60_000
    } else {
        0
    };

    let mut top_libraries: Vec<LibItem> = library_counts
        .into_iter()
        .map(|(name, count)| LibItem { name, count })
        .collect();
    top_libraries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    top_libraries.truncate(8);

    Ok(MediaCatalogSummary {
        total_media,
        unique_genres: unique_genres.len(),
        avg_minutes,
        res_4k,
        res_1440p,
        res_1080p,
        res_720p,
        res_sd,
        top_libraries,
    })
}

async fn query_binge_summary(db: &Database, since_30: DateTime<Utc>) -> Value {
    let sql = db.bind(
        r#"SELECT p."userId", CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), m."title", COALESCE(m."parentId",'') FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."startedAt" >= ? AND m."type" = 'Episode' AND p."durationWatched" >= 60 AND p."userId" IS NOT NULL ORDER BY p."userId", p."startedAt" ASC"#,
    );

    let rows: Vec<(String, String, i64, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(format_utc(since_30))
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(since_30)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    let runs = detect_binge_runs(rows);
    summarize_binge_runs(runs)
}

fn detect_binge_runs(
    rows: Vec<(String, String, i64, String, String)>,
) -> Vec<(String, usize, i64)> {
    let mut runs: Vec<(String, usize, i64)> = Vec::new();
    let mut cur_user = String::new();
    let mut cur_parent = String::new();
    let mut cur_title = String::new();
    let mut run_count = 0_usize;
    let mut run_dur = 0_i64;
    let mut last_end = 0_i64;

    for (u_id, started, dur, title, parent_id) in rows {
        let start_ms = parse_time(&started).map_or(0, |t| t.timestamp_millis());
        let end_ms = start_ms + dur * 1000;
        let series_key = if parent_id.is_empty() {
            title.clone()
        } else {
            parent_id
        };

        if u_id == cur_user && series_key == cur_parent && (start_ms - last_end) <= 45 * 60 * 1000 {
            run_count += 1;
            run_dur += dur;
            last_end = end_ms;
        } else {
            if run_count >= 3 {
                runs.push((cur_title.clone(), run_count, run_dur));
            }
            cur_user = u_id;
            cur_parent = series_key;
            cur_title = title;
            run_count = 1;
            run_dur = dur;
            last_end = end_ms;
        }
    }
    if run_count >= 3 {
        runs.push((cur_title, run_count, run_dur));
    }
    runs
}

fn summarize_binge_runs(runs: Vec<(String, usize, i64)>) -> Value {
    let total_sessions = runs.len();
    let mut total_ep = 0_usize;
    let mut max_ep = 0_usize;
    let mut series_map: HashMap<String, (usize, f64, usize, usize)> = HashMap::new();

    for (title, episodes, dur_sec) in runs {
        total_ep += episodes;
        max_ep = max_ep.max(episodes);
        let entry = series_map.entry(title).or_insert((0, 0.0, 0, 0));
        entry.0 += 1;
        #[allow(clippy::cast_precision_loss)]
        {
            entry.1 += dur_sec as f64 / 3600.0;
        }
        entry.2 = entry.2.max(episodes);
        entry.3 += episodes;
    }

    #[allow(clippy::cast_precision_loss)]
    let avg_ep_per_session = if total_sessions > 0 {
        round_decimals(total_ep as f64 / total_sessions as f64, 1)
    } else {
        0.0
    };

    let mut all_binged: Vec<BingeSeriesItem> = series_map
        .into_iter()
        .map(|(series_title, (sessions, hours, max_run, sum_ep))| {
            #[allow(clippy::cast_precision_loss)]
            let avg = if sessions > 0 {
                round_decimals(sum_ep as f64 / sessions as f64, 1)
            } else {
                0.0
            };
            BingeSeriesItem {
                series_title,
                total_binge_sessions: sessions,
                avg_episodes_per_session: avg,
                max_episodes_in_single_run: max_run,
                total_hours_bunged: round_decimals(hours, 1),
            }
        })
        .collect();
    all_binged.sort_by(|a, b| {
        b.total_binge_sessions
            .cmp(&a.total_binge_sessions)
            .then_with(|| a.series_title.cmp(&b.series_title))
    });
    all_binged.truncate(6);

    json!({
        "totalBingeSessionsMonth": total_sessions,
        "avgEpisodesPerSession": avg_ep_per_session,
        "maxEpisodesInSingleRun": max_ep,
        "allBingedSeries": all_binged,
    })
}

async fn query_taste_summary(
    db: &Database,
    since_30: DateTime<Utc>,
) -> (Vec<GenreBreakdown>, Vec<AcquisitionSuggestion>) {
    let raw_sql = format!(
        r#"SELECT {}, CAST(COALESCE(p."durationWatched",0) AS BIGINT) FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."startedAt" >= ? AND p."durationWatched" >= 60"#,
        list_text(db.driver(), r#"m."genres""#),
    );
    let sql = db.bind(&raw_sql);

    let rows: Vec<(String, i64)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(format_utc(since_30))
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(since_30)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    let mut genre_hours: HashMap<String, f64> = HashMap::new();
    let mut total_hours = 0.0_f64;
    for (genres_raw, dur) in rows {
        #[allow(clippy::cast_precision_loss)]
        let hrs = dur as f64 / 3600.0;
        total_hours += hrs;
        for g in parse_string_list(&genres_raw) {
            if !g.is_empty() {
                if let Some(slot) = genre_hours.get_mut(&g) {
                    *slot += hrs;
                } else {
                    genre_hours.insert(g, hrs);
                }
            }
        }
    }

    let mut top_genres: Vec<GenreBreakdown> = genre_hours
        .into_iter()
        .map(|(name, hrs)| {
            #[allow(clippy::cast_possible_truncation)]
            let pct = if total_hours > 0.0 {
                ((hrs / total_hours) * 100.0).round() as i32
            } else {
                0
            };
            GenreBreakdown {
                name,
                total_hours: round_decimals(hrs, 1),
                percentage: pct,
            }
        })
        .collect();
    top_genres.sort_by(|a, b| {
        b.total_hours
            .total_cmp(&a.total_hours)
            .then_with(|| a.name.cmp(&b.name))
    });
    top_genres.truncate(6);

    let suggestions = top_genres
        .iter()
        .take(2)
        .enumerate()
        .map(|(idx, genre)| AcquisitionSuggestion {
            category: "Genre",
            title: genre.name.clone(),
            reason: format!(
                "{:.1}h visionnées, soit {}% du temps total.",
                genre.total_hours, genre.percentage
            ),
            score_percent: genre.percentage,
            badge: format!("N° {}", idx + 1),
        })
        .collect();

    (top_genres, suggestions)
}
