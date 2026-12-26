//! Compact per-media detail metrics.
//!
//! Mirrors Go's `internal/api/media_metrics.go` (`recoveredDetailMetrics`).

use std::cmp::Ordering;
use std::collections::HashMap;

use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use crate::routes::media_streams::sql_rows::{
    SqlArg, float_to_value, media_string, query_json_rows,
};

const COUNTERS_SQL: &str = concat!(
    r#"COALESCE(SUM(p."pauseCount"),0) AS "pauseCount","#,
    r#"COALESCE(SUM(p."audioChanges"),0) AS "audioChanges","#,
    r#"COALESCE(SUM(p."subtitleChanges"),0) AS "subtitleChanges","#,
    r#"COALESCE(SUM(p."seekCount"),0) AS "seekCount","#,
    r#"COALESCE(SUM(p."rewatchCount"),0) AS "rewatchCount","#,
    r#"COALESCE(SUM(p."speedChangeCount"),0) AS "speedChangeCount","#,
    r#"MAX(p."maxPlaybackRate") AS "maxPlaybackRate""#
);

const COUNTER_KEYS: [&str; 6] = [
    "pauseCount",
    "audioChanges",
    "subtitleChanges",
    "seekCount",
    "rewatchCount",
    "speedChangeCount",
];

/// Aggregates viewer rankings, audio/subtitle distributions, completion buckets,
/// and counter timeline for a media detail view.
pub async fn recovered_detail_metrics(
    db: &Database,
    base: &str,
    args: &[SqlArg],
    id: &str,
    runtime_ms: f64,
    full: bool,
) -> Result<Map<String, Value>, sqlx::Error> {
    let family = r#" FROM valid p LEFT JOIN "User" u ON u."id"=p."userId" JOIN catalog c ON c."id"=p."mediaId" WHERE p."mediaId" IN (SELECT "member" FROM family WHERE "root"=?)"#;

    if !full {
        let mut params = args.to_vec();
        params.push(SqlArg::Text(id.to_owned()));
        let sql = format!("{base}SELECT {COUNTERS_SQL}{family}");
        let rows = query_json_rows(db, &sql, &params).await?;
        return Ok(rows.into_iter().next().unwrap_or_default());
    }

    let mut params = args.to_vec();
    params.push(SqlArg::Text(id.to_owned()));
    let sql = format!(
        r#"{base}SELECT u."id" AS "uid",u."username",p."audioLanguage",p."audioCodec",p."subtitleLanguage",p."subtitleCodec",p."startedAt",p."durationWatched",COUNT(*) AS "plays",{COUNTERS_SQL}{family} GROUP BY u."id",u."username",p."audioLanguage",p."audioCodec",p."subtitleLanguage",p."subtitleCodec",p."startedAt",p."durationWatched""#
    );
    let rows = query_json_rows(db, &sql, &params).await?;
    Ok(aggregate_detail_rows(&rows, runtime_ms, db.driver()))
}

fn aggregate_detail_rows(
    rows: &[Map<String, Value>],
    runtime_ms: f64,
    driver: DatabaseDriver,
) -> Map<String, Value> {
    let mut viewers: HashMap<(Option<String>, Option<String>), (i64, i64)> = HashMap::new();
    let mut audio: HashMap<(Option<String>, Option<String>), i64> = HashMap::new();
    let mut subtitles: HashMap<(Option<String>, Option<String>), i64> = HashMap::new();
    let mut completion: HashMap<i64, i64> = HashMap::new();
    let mut timeline: HashMap<String, [i64; 6]> = HashMap::new();
    let mut totals = [0_i64; 6];
    let mut max_rate: Option<f64> = None;

    for row in rows {
        let uid = row.get("uid").and_then(Value::as_str).map(str::to_owned);
        let uname = row
            .get("username")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let alang = row
            .get("audioLanguage")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let acodec = row
            .get("audioCodec")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let slang = row
            .get("subtitleLanguage")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let scodec = row
            .get("subtitleCodec")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let started = media_string(row.get("startedAt")).to_owned();
        let plays = row.get("plays").and_then(Value::as_i64).unwrap_or(0);
        let watched_ms = row
            .get("durationWatched")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            * 1000;

        let viewer = viewers.entry((uid, uname)).or_insert((0, 0));
        viewer.0 += plays;
        viewer.1 += watched_ms * plays;

        *audio.entry((alang, acodec)).or_insert(0) += plays;
        *subtitles.entry((slang, scodec)).or_insert(0) += plays;

        if let Some(bucket) = completion_bucket(watched_ms, runtime_ms) {
            *completion.entry(bucket).or_insert(0) += plays;
        }

        let mut row_counts = [0_i64; 6];
        let mut has_counters = false;
        for (i, key) in COUNTER_KEYS.iter().enumerate() {
            let val = row.get(*key).and_then(Value::as_i64).unwrap_or(0);
            row_counts[i] = val;
            totals[i] += val;
            has_counters |= val != 0;
        }
        if has_counters {
            let point = timeline.entry(started).or_insert([0_i64; 6]);
            for (dst, src) in point.iter_mut().zip(row_counts) {
                *dst += src;
            }
        }
        if let Some(rate) = row.get("maxPlaybackRate").and_then(Value::as_f64)
            && max_rate.is_none_or(|prev| rate > prev)
        {
            max_rate = Some(rate);
        }
    }

    build_detail_metrics_result(
        viewers, audio, subtitles, completion, timeline, totals, max_rate, driver,
    )
}

/// Returns the lower bound of the 10 % completion slice (`0`, `10`, ... `90`), the
/// last one also holding finished plays; `None` when the runtime is unknown.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn completion_bucket(watched_ms: i64, runtime_ms: f64) -> Option<i64> {
    (runtime_ms > 0.0).then(|| {
        let tenths = (watched_ms as f64 * 10.0 / runtime_ms).floor();
        tenths.clamp(0.0, 9.0) as i64 * 10
    })
}

#[allow(clippy::too_many_arguments)]
fn build_detail_metrics_result(
    viewers: HashMap<(Option<String>, Option<String>), (i64, i64)>,
    audio: HashMap<(Option<String>, Option<String>), i64>,
    subtitles: HashMap<(Option<String>, Option<String>), i64>,
    completion: HashMap<i64, i64>,
    timeline: HashMap<String, [i64; 6]>,
    totals: [i64; 6],
    max_rate: Option<f64>,
    driver: DatabaseDriver,
) -> Map<String, Value> {
    let mut viewer_list: Vec<_> = viewers.into_iter().collect();
    viewer_list.sort_by(|((_id_a, name_a), (_, wa)), ((_id_b, name_b), (_, wb))| {
        wb.cmp(wa).then_with(|| match (name_a, name_b) {
            (Some(a), Some(b)) => a.cmp(b),
            (None, None) => Ordering::Equal,
            (Some(_), None) => {
                if driver == DatabaseDriver::Postgres {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
            (None, Some(_)) => {
                if driver == DatabaseDriver::Postgres {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            }
        })
    });
    let viewers_json: Vec<Value> = viewer_list
        .into_iter()
        .map(|((uid, uname), (plays, watch_time_ms))| {
            json!({
                "userId": uid,
                "username": uname,
                "plays": plays,
                "watchTimeMs": watch_time_ms,
            })
        })
        .collect();

    let audio_dist = sort_language_distribution(audio);
    let sub_dist = sort_language_distribution(subtitles);

    let mut buckets: Vec<(i64, i64)> = completion.into_iter().collect();
    buckets.sort_by_key(|(pct, _)| *pct);
    let completion_json: Vec<Value> = buckets
        .into_iter()
        .map(|(percent, count)| json!({ "percent": percent, "count": count }))
        .collect();

    let mut timeline_entries: Vec<(String, [i64; 6])> = timeline.into_iter().collect();
    timeline_entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    let timeline_json: Vec<Value> = timeline_entries
        .into_iter()
        .filter(|(_, counts)| counts.iter().sum::<i64>() > 0)
        .map(|(at, counts)| {
            let mut obj = Map::new();
            obj.insert("startedAt".to_owned(), Value::String(at));
            for (key, count) in COUNTER_KEYS.iter().zip(counts) {
                obj.insert((*key).to_owned(), Value::Number(count.into()));
            }
            Value::Object(obj)
        })
        .collect();

    let mut result = Map::new();
    result.insert("viewers".to_owned(), Value::Array(viewers_json));
    result.insert("audioDistribution".to_owned(), Value::Array(audio_dist));
    result.insert("subtitleDistribution".to_owned(), Value::Array(sub_dist));
    result.insert("completion".to_owned(), Value::Array(completion_json));
    result.insert("counterTimeline".to_owned(), Value::Array(timeline_json));
    result.insert(
        "maxPlaybackRate".to_owned(),
        max_rate.map_or(Value::Null, float_to_value),
    );
    for (key, total) in COUNTER_KEYS.iter().zip(totals) {
        result.insert((*key).to_owned(), Value::Number(total.into()));
    }
    result
}

fn sort_language_distribution(map: HashMap<(Option<String>, Option<String>), i64>) -> Vec<Value> {
    let mut entries: Vec<_> = map.into_iter().collect();
    entries.sort_by(|((la, ca), count_a), ((lb, cb), count_b)| {
        count_b.cmp(count_a).then_with(|| {
            let ka = format!(
                "{}\0{}",
                la.as_deref().unwrap_or(""),
                ca.as_deref().unwrap_or("")
            );
            let kb = format!(
                "{}\0{}",
                lb.as_deref().unwrap_or(""),
                cb.as_deref().unwrap_or("")
            );
            ka.cmp(&kb)
        })
    });
    entries
        .into_iter()
        .map(|((language, codec), count)| {
            json!({
                "language": language.unwrap_or_default(),
                "codec": codec.unwrap_or_default(),
                "count": count,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::completion_bucket;

    #[test]
    fn completion_buckets_are_tenths_of_the_runtime() {
        assert_eq!(completion_bucket(0, 1000.0), Some(0));
        assert_eq!(completion_bucket(469, 1000.0), Some(40));
        assert_eq!(completion_bucket(999, 1000.0), Some(90));
        assert_eq!(completion_bucket(5000, 1000.0), Some(90));
        assert_eq!(completion_bucket(10, 0.0), None);
    }
}
