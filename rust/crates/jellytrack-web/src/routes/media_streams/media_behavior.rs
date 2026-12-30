//! Streaming behaviour summaries of a media detail view: replayed ranges, speed
//! changes, track switches and language segments.

use std::collections::HashMap;

use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use crate::responses::first_non_empty;
use crate::routes::media_streams::sql_rows::{SqlArg, media_number, media_string, query_json_rows};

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

    let mut signals = BehaviorSignals::default();
    for playback in rows.chunk_by(|a, b| a.get("id") == b.get("id")) {
        signals.add_playback(playback);
    }
    Ok(json!({
        "ranges": top_signals(signals.ranges),
        "speeds": top_signals(signals.speeds),
        "switches": top_signals(signals.switches),
        "languageSegments": top_signals(signals.segments),
    }))
}

/// Audio or subtitle track selected since `start` milliseconds.
struct TrackSpan {
    kind: &'static str,
    label: String,
    start: f64,
}

#[derive(Default)]
struct BehaviorSignals {
    ranges: HashMap<String, BehaviorSignal>,
    speeds: HashMap<String, BehaviorSignal>,
    switches: HashMap<String, BehaviorSignal>,
    segments: HashMap<String, BehaviorSignal>,
}

impl BehaviorSignals {
    /// Adds the telemetry of one playback: one row per event, ordered by position.
    fn add_playback(&mut self, rows: &[Map<String, Value>]) {
        let Some(playback) = rows.first() else {
            return;
        };
        let sid = media_string(playback.get("id"));
        let track = |language: &str, codec: &str| {
            format_lang_codec(
                media_string(playback.get(language)),
                media_string(playback.get(codec)),
            )
        };
        let mut audio = TrackSpan {
            kind: "audio",
            label: track("audioLanguage", "audioCodec"),
            start: 0.0,
        };
        let mut subtitle = TrackSpan {
            kind: "subtitle",
            label: track("subtitleLanguage", "subtitleCodec"),
            start: 0.0,
        };
        let mut end = media_number(playback.get("durationWatched")) * 1000.0;

        for row in rows {
            let Some(event_type) = row.get("eventType").and_then(Value::as_str) else {
                continue;
            };
            let position = media_number(row.get("positionMs"));
            end = end.max(position);
            let Ok(meta) =
                serde_json::from_str::<Map<String, Value>>(media_string(row.get("metadata")))
            else {
                continue;
            };
            match event_type {
                "seek" | "replay" => self.add_range(event_type, &meta, sid),
                "speed_change" => self.add_speed(&meta, sid),
                "audio_change" => self.add_switch(&mut audio, &meta, position, sid),
                "subtitle_change" => self.add_switch(&mut subtitle, &meta, position, sid),
                _ => {}
            }
        }
        self.add_segment(&audio, end, sid);
        self.add_segment(&subtitle, end, sid);
    }

    fn add_range(&mut self, event_type: &str, meta: &Map<String, Value>, sid: &str) {
        let position = |key: &str| {
            meta.get(key)
                .and_then(Value::as_f64)
                .filter(|ms| *ms >= 0.0)
        };
        if let (Some(from), Some(to)) = (position("fromMs"), position("toMs")) {
            let label = format!("{:.0} → {:.0} s", from / 1000.0, to / 1000.0);
            let key = format!("{event_type}:{label}");
            add_signal(&mut self.ranges, key, label, event_type, sid);
        }
    }

    fn add_speed(&mut self, meta: &Map<String, Value>, sid: &str) {
        let mut rate = media_number(meta.get("toRate"));
        if rate == 0.0 {
            rate = media_number(meta.get("playbackRate"));
        }
        if rate > 0.0 && (rate - 1.0).abs() > f64::EPSILON {
            let label = format!("{rate}×");
            add_signal(&mut self.speeds, label.clone(), label, "speed_change", sid);
        }
    }

    fn add_switch(
        &mut self,
        track: &mut TrackSpan,
        meta: &Map<String, Value>,
        position: f64,
        sid: &str,
    ) {
        let from = recovered_change_label(meta.get("from"));
        let to = recovered_change_label(meta.get("to"));
        if !from.is_empty() || !to.is_empty() {
            let label = format!("{from} → {to}");
            let key = format!("{}:{label}", track.kind);
            add_signal(&mut self.switches, key, label, track.kind, sid);
        }
        if track.label.is_empty() {
            track.label = from;
        }
        self.add_segment(track, position, sid);
        track.label = to;
        track.start = position;
    }

    fn add_segment(&mut self, track: &TrackSpan, end: f64, sid: &str) {
        let TrackSpan { kind, label, start } = track;
        if label.is_empty() || end <= *start {
            return;
        }
        // To the minute: viewers who stop seconds apart heard the same passage.
        let display = format!("{label} · {}–{}", clock(*start), clock(end));
        let key = format!("{kind}:{display}");
        add_signal(&mut self.segments, key, display, kind, sid);
    }
}

/// Position in a title, as hours and minutes.
#[allow(clippy::cast_possible_truncation)]
fn clock(position_ms: f64) -> String {
    let minutes = (position_ms / 60_000.0).round() as i64;
    format!("{}:{:02}", minutes / 60, minutes % 60)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passages_are_timed_in_hours_and_minutes() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(9_032_000.0), "2:31");
    }
}
