//! Admin media analysis and binge/taste insights (`GET /api/media/analysis`).
//!
//! Mirrors Go's `recoveredMediaAnalysis` and `recoveredMediaInsights`.

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::Extension;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{DateTime, Duration, Utc};
use jellytrack_auth::Principal;
use serde_json::{Map, Value, json};

use crate::responses::{json_error, json_response, query_map};
use crate::routes::media_streams::media_base::{RECOVERED_ITEM_SELECT, recovered_media_base};
use crate::routes::media_streams::sql_rows::{
    SqlArg, float_to_value, media_number, media_quality, media_string, media_string_list,
    query_json_rows,
};
use crate::state::AppState;

/// `GET /api/media/analysis` (admin-only)
pub async fn media_analysis(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if !principal.is_admin() {
        return json_error(StatusCode::FORBIDDEN, "Accès administrateur requis.");
    }
    let query = query_map(&uri);
    let (base, args) = match recovered_media_base(&state, Some(&principal), &headers, &query).await
    {
        Ok(res) => res,
        Err(err_resp) => return err_resp,
    };

    let catalog_sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."type" IN ('Movie','Series','MusicAlbum')"#
    );
    let mut sess_args = Vec::with_capacity(args.len() + 1);
    sess_args.extend_from_slice(&args);
    sess_args.push(SqlArg::Time(Utc::now() - Duration::days(30)));
    let sess_sql = format!(
        r#"{base}SELECT p."id",p."userId",u."username",p."startedAt",p."durationWatched",m."type",m."genres",m."artist",series."id" AS "seriesId",series."title" AS "seriesTitle" FROM valid p JOIN catalog m ON m."id"=p."mediaId" LEFT JOIN "User" u ON u."id"=p."userId" LEFT JOIN family f ON f."member"=m."id" AND f."root" IN (SELECT "id" FROM catalog WHERE "type"='Series') LEFT JOIN catalog series ON series."id"=f."root" WHERE p."startedAt">=? ORDER BY p."userId",p."startedAt",p."id""#
    );

    let (catalog, sessions) = match tokio::try_join!(
        async {
            query_json_rows(&state.db, &catalog_sql, &args)
                .await
                .map_err(|_| {
                    json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de charger les analyses.",
                    )
                })
        },
        async {
            query_json_rows(&state.db, &sess_sql, &sess_args)
                .await
                .map_err(|_| {
                    json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de charger les tendances.",
                    )
                })
        },
    ) {
        Ok(res) => res,
        Err(err_resp) => return err_resp,
    };

    let mut genres: HashMap<String, i64> = HashMap::new();
    let mut quality: HashMap<String, i64> = HashMap::new();
    let mut libraries: HashMap<String, i64> = HashMap::new();
    let mut total_duration = 0.0_f64;
    let mut duration_count = 0_usize;

    for row in &catalog {
        for g in media_string_list(row.get("genres")) {
            if !g.trim().is_empty() {
                *genres.entry(g).or_insert(0) += 1;
            }
        }
        if media_string(row.get("type")) != "MusicAlbum" {
            let q = media_quality(media_string(row.get("displayResolution")));
            if !q.is_empty() {
                *quality.entry(q.to_owned()).or_insert(0) += 1;
            }
        }
        let lib = media_string(row.get("library"));
        if !lib.is_empty() {
            *libraries.entry(lib.to_owned()).or_insert(0) += 1;
        }
        let d = media_number(row.get("durationMs"));
        if d > 0.0 {
            total_duration += d;
            duration_count += 1;
        }
    }

    let avg_duration = if duration_count > 0 {
        #[allow(clippy::cast_precision_loss)]
        {
            total_duration / (duration_count as f64)
        }
    } else {
        0.0
    };

    let (binge, taste) = recovered_media_insights(&sessions);
    json_response(
        StatusCode::OK,
        &json!({
            "totalMedia": catalog.len(),
            "uniqueGenres": genres.len(),
            "averageDurationMs": avg_duration,
            "genres": sorted_counts(genres),
            "quality": sorted_counts(quality),
            "libraries": sorted_counts(libraries),
            "binge": binge,
            "taste": taste,
        }),
    )
}

fn sorted_counts(map: HashMap<String, i64>) -> Vec<Value> {
    let mut entries: Vec<(String, i64)> = map.into_iter().collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    entries
        .into_iter()
        .map(|(name, count)| json!({ "name": name, "count": count }))
        .collect()
}

/// Computes binge-watching runs and taste/acquisition insights from 30-day sessions
/// ordered by user and start time.
pub fn recovered_media_insights(sessions: &[Map<String, Value>]) -> (Value, Value) {
    (binge_insights(sessions), taste_insights(sessions))
}

#[derive(Default)]
struct BingeStats {
    title: String,
    runs: usize,
    episodes: usize,
    max: usize,
    seconds: f64,
    users: HashMap<String, usize>,
}

/// Consecutive episodes of one series watched by one user.
struct BingeRun<'a> {
    user_id: &'a str,
    username: &'a str,
    series_id: &'a str,
    series_title: &'a str,
    episodes: usize,
    seconds: f64,
    last_end: DateTime<Utc>,
}

impl BingeRun<'_> {
    /// Counts the run when it is long enough to be a binge.
    fn record(self, series: &mut HashMap<String, BingeStats>) {
        if self.episodes < 3 {
            return;
        }
        let stats = series.entry(self.series_id.to_owned()).or_default();
        self.series_title.clone_into(&mut stats.title);
        stats.runs += 1;
        stats.episodes += self.episodes;
        stats.seconds += self.seconds;
        stats.max = stats.max.max(self.episodes);
        *stats.users.entry(self.username.to_owned()).or_insert(0) += self.episodes;
    }
}

fn binge_insights(sessions: &[Map<String, Value>]) -> Value {
    let mut series: HashMap<String, BingeStats> = HashMap::new();
    let mut current: Option<BingeRun<'_>> = None;
    for row in sessions {
        let user_id = media_string(row.get("userId"));
        let series_id = media_string(row.get("seriesId"));
        let Ok(start) = DateTime::parse_from_rfc3339(media_string(row.get("startedAt"))) else {
            continue;
        };
        if media_string(row.get("type")) != "Episode" || user_id.is_empty() || series_id.is_empty()
        {
            continue;
        }
        let start = start.with_timezone(&Utc);
        let continues = current.as_ref().is_some_and(|run| {
            run.user_id == user_id
                && run.series_id == series_id
                && start - run.last_end <= Duration::minutes(45)
        });
        if !continues && let Some(finished) = current.take() {
            finished.record(&mut series);
        }
        let run = current.get_or_insert_with(|| BingeRun {
            user_id,
            username: media_string(row.get("username")),
            series_id,
            series_title: media_string(row.get("seriesTitle")),
            episodes: 0,
            seconds: 0.0,
            last_end: start,
        });
        let watched = media_number(row.get("durationWatched"));
        run.episodes += 1;
        run.seconds += watched;
        #[allow(clippy::cast_possible_truncation)]
        {
            run.last_end = start + Duration::seconds(watched as i64);
        }
    }
    if let Some(finished) = current {
        finished.record(&mut series);
    }

    let mut entries: Vec<(String, BingeStats)> = series.into_iter().collect();
    entries.sort_by(|a, b| b.1.runs.cmp(&a.1.runs).then_with(|| a.0.cmp(&b.0)));
    let total_runs: usize = entries.iter().map(|(_, stats)| stats.runs).sum();
    let all: Vec<Value> = entries
        .into_iter()
        .map(|(series_id, stats)| {
            let top_user = stats
                .users
                .iter()
                .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                .map(|(name, _)| name);
            #[allow(clippy::cast_precision_loss)]
            let average = (stats.episodes as f64) / (stats.runs as f64);
            json!({
                "seriesId": series_id,
                "seriesTitle": stats.title,
                "totalBingeSessions": stats.runs,
                "avgEpisodesPerSession": average,
                "maxEpisodesInSingleRun": stats.max,
                "topBingerUsername": top_user,
                "totalHoursBunged": stats.seconds / 3600.0,
            })
        })
        .collect();
    json!({ "allBingedSeries": all, "totalBingeSessionsMonth": total_runs })
}

fn taste_insights(sessions: &[Map<String, Value>]) -> Value {
    let mut genres: HashMap<String, (f64, f64)> = HashMap::new();
    let mut artists: HashMap<String, (f64, f64)> = HashMap::new();
    let mut total_seconds = 0.0_f64;
    let add = |scores: &mut HashMap<String, (f64, f64)>, name: &str, seconds: f64| {
        let name = name.trim();
        if !name.is_empty() {
            let entry = scores.entry(name.to_owned()).or_default();
            entry.0 += seconds;
            entry.1 += 1.0;
        }
    };
    for row in sessions {
        let seconds = media_number(row.get("durationWatched"));
        total_seconds += seconds;
        for genre in media_string_list(row.get("genres")) {
            add(&mut genres, &genre, seconds);
        }
        add(&mut artists, media_string(row.get("artist")), seconds);
    }

    let total_hours = total_seconds / 3600.0;
    let mut top_genres = rank_taste_scores(genres, total_seconds);
    let mut top_artists = rank_taste_scores(artists, total_seconds);

    let mut demands: Vec<Value> = top_genres
        .iter()
        .take(2)
        .map(|genre| {
            json!({
                "kind": "genre",
                "name": genre["name"],
                "hours": genre["hours"],
                "percentage": genre["percentage"],
                "plays": genre["plays"],
            })
        })
        .collect();
    demands.extend(top_artists.first().map(|artist| {
        json!({
            "kind": "artist",
            "name": artist["name"],
            "hours": artist["hours"],
            "plays": artist["plays"],
        })
    }));
    let suggestions: Vec<Value> = demands
        .iter()
        .map(|demand| acquisition_suggestion(demand, total_hours))
        .collect();
    top_genres.truncate(8);
    top_artists.truncate(6);

    json!({
        "topGenres": top_genres,
        "topArtists": top_artists,
        "acquisitionSuggestions": suggestions,
        "demandSuggestions": demands,
        "totalAnalyzedHours": total_hours,
    })
}

fn rank_taste_scores(scores: HashMap<String, (f64, f64)>, total_seconds: f64) -> Vec<Value> {
    let mut entries: Vec<(String, f64, f64)> = scores
        .into_iter()
        .map(|(name, (secs, plays))| (name, secs, plays))
        .collect();
    entries.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    entries
        .into_iter()
        .map(|(name, secs, plays)| {
            let pct = if total_seconds > 0.0 {
                secs / total_seconds * 100.0
            } else {
                0.0
            };
            json!({
                "name": name,
                "seconds": secs,
                "plays": plays,
                "hours": secs / 3600.0,
                "percentage": pct,
            })
        })
        .collect()
}

fn acquisition_suggestion(demand: &Value, total_hours: f64) -> Value {
    let mut map = demand.as_object().cloned().unwrap_or_default();
    let hours = media_number(demand.get("hours"));
    let plays = media_number(demand.get("plays"));
    let name = media_string(demand.get("name"));
    let share = if total_hours > 0.0 {
        (hours / total_hours * 100.0).round().min(100.0)
    } else {
        0.0
    };
    let (category, title) = if media_string(demand.get("kind")) == "artist" {
        ("Artiste", format!("Compléter la collection de {name}"))
    } else {
        ("Genre", format!("Enrichir la collection {name}"))
    };
    map.insert(
        "scoreKind".to_owned(),
        Value::String("watch_share".to_owned()),
    );
    map.insert("category".to_owned(), Value::String(category.to_owned()));
    map.insert("title".to_owned(), Value::String(title));
    map.insert(
        "reason".to_owned(),
        Value::String(format!("{hours:.1}h sur {plays} lectures.")),
    );
    map.insert(
        "badge".to_owned(),
        Value::String("Demande mesurée".to_owned()),
    );
    map.insert("scorePercent".to_owned(), float_to_value(share));
    Value::Object(map)
}
