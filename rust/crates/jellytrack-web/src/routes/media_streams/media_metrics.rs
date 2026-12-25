//! Compact per-media detail metrics and streaming behavioral telemetry summaries.
//!
//! Mirrors Go's `internal/api/media_metrics.go` (`recoveredDetailMetrics`) and
//! `recoveredMediaBehavior` in `internal/api/media_recovery.go`.

use std::cmp::Ordering;
use std::collections::HashMap;

use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use crate::responses::first_non_empty;
use crate::routes::media_streams::sql_rows::{
    SqlArg, float_to_value, media_number, media_string, query_json_rows,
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
    let percent_expr = if runtime_ms > 0.0 {
        params.push(SqlArg::Float(runtime_ms));
        params.push(SqlArg::Float(runtime_ms));
        r#"CASE WHEN p."durationWatched"*1000>=? THEN 90 ELSE CAST((p."durationWatched"*1000.0/?)/10 AS INTEGER)*10 END"#
    } else {
        "NULL"
    };
    params.push(SqlArg::Text(id.to_owned()));

    let sql = format!(
        r#"{base}SELECT u."id" AS "uid",u."username",p."audioLanguage",p."audioCodec",p."subtitleLanguage",p."subtitleCodec",p."startedAt",{percent_expr} AS "percent",COUNT(*) AS "plays",SUM(p."durationWatched")*1000 AS "watchTimeMs",{COUNTERS_SQL}{family} GROUP BY u."id",u."username",p."audioLanguage",p."audioCodec",p."subtitleLanguage",p."subtitleCodec",p."startedAt","percent""#
    );
    let rows = query_json_rows(db, &sql, &params).await?;
    Ok(aggregate_detail_rows(&rows, db.driver()))
}

fn aggregate_detail_rows(
    rows: &[Map<String, Value>],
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
        let watched = row.get("watchTimeMs").and_then(Value::as_i64).unwrap_or(0);

        let viewer = viewers.entry((uid, uname)).or_insert((0, 0));
        viewer.0 += plays;
        viewer.1 += watched;

        *audio.entry((alang, acodec)).or_insert(0) += plays;
        *subtitles.entry((slang, scodec)).or_insert(0) += plays;

        if let Some(bucket) = row.get("percent").and_then(Value::as_i64) {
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

struct BehaviorSignal {
    label: String,
    kind: String,
    count: usize,
    sessions: usize,
    last_session: String,
}

fn add_signal(
    target: &mut HashMap<String, BehaviorSignal>,
    key: String,
    label: String,
    kind: &str,
    sid: &str,
) {
    let entry = target.entry(key).or_insert_with(|| BehaviorSignal {
        label,
        kind: kind.to_owned(),
        count: 0,
        sessions: 0,
        last_session: String::new(),
    });
    entry.count += 1;
    if entry.sessions == 0 || entry.last_session != sid {
        entry.sessions += 1;
        sid.clone_into(&mut entry.last_session);
    }
}

fn recovered_change_label(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(record)) => {
            let mut label = first_non_empty(&[
                record.get("language").and_then(Value::as_str),
                record.get("displayTitle").and_then(Value::as_str),
                record.get("title").and_then(Value::as_str),
                record.get("name").and_then(Value::as_str),
            ]);
            if let Some(codec) = record
                .get("codec")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
            {
                if label.is_empty() {
                    codec.clone_into(&mut label);
                } else {
                    label = format!("{label} ({codec})");
                }
            }
            label
        }
        _ => String::new(),
    }
}

/// Computes bounded behavioral summaries (seek/replay ranges, speed changes, track switches,
/// and language segments) for a media detail view.
#[allow(clippy::too_many_lines)]
pub async fn recovered_media_behavior(
    db: &Database,
    base: &str,
    args: &[SqlArg],
    id: &str,
) -> Result<Value, sqlx::Error> {
    let mut params = args.to_vec();
    params.push(SqlArg::Text(id.to_owned()));
    let sql = format!(
        r#"{base}SELECT p."id",p."durationWatched",p."audioLanguage",p."audioCodec",p."subtitleLanguage",p."subtitleCodec",e."eventType",e."positionMs",e."metadata" FROM valid p LEFT JOIN "TelemetryEvent" e ON e."playbackId"=p."id" AND e."serverId"=p."serverId" WHERE p."mediaId" IN (SELECT "member" FROM family WHERE "root"=?) AND (e."id" IS NOT NULL OR COALESCE(p."audioLanguage",'')<>'' OR COALESCE(p."subtitleLanguage",'')<>'') ORDER BY p."id",e."positionMs",e."id""#
    );
    let rows = query_json_rows(db, &sql, &params).await?;

    let mut ranges = HashMap::new();
    let mut speeds = HashMap::new();
    let mut switches = HashMap::new();
    let mut segments = HashMap::new();

    let mut current = String::new();
    let mut duration = 0.0_f64;
    let mut labels = [String::new(), String::new()];
    let mut starts = [0.0_f64, 0.0_f64];
    let mut furthest = 0.0_f64;

    let record_segment = |segments: &mut HashMap<String, BehaviorSignal>,
                          current: &str,
                          labels: &[String; 2],
                          starts: &[f64; 2],
                          kind: &str,
                          end: f64| {
        let index = usize::from(kind == "subtitle");
        if labels[index].is_empty() || end <= starts[index] {
            return;
        }
        let label = &labels[index];
        let key = format!("{kind}:{label}:{}:{end}", starts[index]);
        let display = format!(
            "{label} · {:.0}–{:.0} s",
            starts[index] / 1000.0,
            end / 1000.0
        );
        add_signal(segments, key, display, kind, current);
    };

    for row in &rows {
        let sid = media_string(row.get("id"));
        if sid != current {
            if !current.is_empty() {
                let end = duration.max(furthest);
                record_segment(&mut segments, &current, &labels, &starts, "audio", end);
                record_segment(&mut segments, &current, &labels, &starts, "subtitle", end);
            }
            sid.clone_into(&mut current);
            duration = media_number(row.get("durationWatched")) * 1000.0;
            furthest = 0.0;
            labels = [
                format_lang_codec(
                    media_string(row.get("audioLanguage")),
                    media_string(row.get("audioCodec")),
                ),
                format_lang_codec(
                    media_string(row.get("subtitleLanguage")),
                    media_string(row.get("subtitleCodec")),
                ),
            ];
            starts = [0.0, 0.0];
        }

        let Some(event_type) = row.get("eventType").and_then(Value::as_str) else {
            continue;
        };
        let pos = media_number(row.get("positionMs"));
        if pos > furthest {
            furthest = pos;
        }
        let Ok(meta) =
            serde_json::from_str::<Map<String, Value>>(media_string(row.get("metadata")))
        else {
            continue;
        };

        match event_type {
            "seek" | "replay" => {
                if let (Some(from), Some(to)) = (
                    meta.get("fromMs").and_then(Value::as_f64),
                    meta.get("toMs").and_then(Value::as_f64),
                ) && from >= 0.0
                    && to >= 0.0
                {
                    let label = format!("{:.0} → {:.0} s", from / 1000.0, to / 1000.0);
                    add_signal(
                        &mut ranges,
                        format!("{event_type}:{label}"),
                        label,
                        event_type,
                        sid,
                    );
                }
            }
            "speed_change" => {
                let mut rate = media_number(meta.get("toRate"));
                if rate == 0.0 {
                    rate = media_number(meta.get("playbackRate"));
                }
                if rate > 0.0 && (rate - 1.0).abs() > f64::EPSILON {
                    let label = format!("{rate}×");
                    add_signal(&mut speeds, label.clone(), label, "speed_change", sid);
                }
            }
            "audio_change" | "subtitle_change" => {
                let kind = event_type.strip_suffix("_change").unwrap_or(event_type);
                let index = usize::from(kind == "subtitle");
                let from = recovered_change_label(meta.get("from"));
                let to = recovered_change_label(meta.get("to"));
                if !from.is_empty() || !to.is_empty() {
                    let label = format!("{from} → {to}");
                    add_signal(&mut switches, format!("{kind}:{label}"), label, kind, sid);
                }
                if labels[index].is_empty() && !from.is_empty() {
                    labels[index] = from;
                }
                record_segment(&mut segments, &current, &labels, &starts, kind, pos);
                labels[index] = to;
                starts[index] = pos;
            }
            _ => {}
        }
    }

    if !current.is_empty() {
        let end = duration.max(furthest);
        record_segment(&mut segments, &current, &labels, &starts, "audio", end);
        record_segment(&mut segments, &current, &labels, &starts, "subtitle", end);
    }

    Ok(json!({
        "ranges": top_signals(ranges),
        "speeds": top_signals(speeds),
        "switches": top_signals(switches),
        "languageSegments": top_signals(segments),
    }))
}

fn format_lang_codec(lang: &str, codec: &str) -> String {
    if !lang.is_empty() && !codec.is_empty() {
        format!("{lang} ({codec})")
    } else {
        lang.to_owned()
    }
}

fn top_signals(signals: HashMap<String, BehaviorSignal>) -> Vec<Value> {
    let mut list: Vec<BehaviorSignal> = signals.into_values().collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
    list.truncate(6);
    list.into_iter()
        .map(|s| {
            json!({
                "label": s.label,
                "kind": s.kind,
                "count": s.count,
                "sessions": s.sessions,
            })
        })
        .collect()
}
