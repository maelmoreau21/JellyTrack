//! RFC 4180 CSV (with spreadsheet formula-injection escaping) and JSON log export.

use std::collections::HashMap;

use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use crate::responses::{first_non_empty, json_error, json_response};

use crate::enrichment::map_str;

type ActiveStreamAudioRow = (String, String, String, Option<i64>, String);

pub(super) async fn write_history_export(
    db: &Database,
    query: &HashMap<String, String>,
    items: &[Map<String, Value>],
) -> Response {
    let active_sql = r#"SELECT "serverId", "userId", "mediaId", CAST("bitrate" AS BIGINT), COALESCE("audioCodec",'') FROM "ActiveStream" ORDER BY "lastPingAt" ASC"#;
    let active_rows: Result<Vec<ActiveStreamAudioRow>, sqlx::Error> = match db {
        Database::Sqlite(pool) => sqlx::query_as(active_sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(active_sql).fetch_all(pool).await,
    };
    let Ok(active_rows) = active_rows else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible d’exporter l’historique.",
        );
    };

    let mut active: HashMap<(String, String, String), (Option<i64>, String)> =
        HashMap::with_capacity(active_rows.len());
    for (server, user, media, rate, codec) in active_rows {
        active.insert((server, user, media), (rate, codec));
    }

    let exported: Vec<Map<String, Value>> = items
        .iter()
        .map(|item| build_export_row(item, &active))
        .collect();

    if query.get("format").map(String::as_str) == Some("json") {
        let mut resp = json_response(
            StatusCode::OK,
            &Value::Array(exported.into_iter().map(Value::Object).collect()),
        );
        resp.headers_mut().insert(
            CONTENT_DISPOSITION,
            HeaderValue::from_static(r#"attachment; filename="jellytrack_logs_export.json""#),
        );
        return resp;
    }

    let csv_body = render_history_csv(&exported);
    let mut resp = (StatusCode::OK, csv_body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        HeaderValue::from_static(r#"attachment; filename="jellytrack_logs_export.csv""#),
    );
    resp
}

fn resolve_export_audio(
    item: &Map<String, Value>,
    live: Option<&(Option<i64>, String)>,
) -> (Value, Value) {
    let mut rate = item.get("audioBitrateKbps").cloned().unwrap_or(Value::Null);
    let kind = map_str(item, "type");
    if rate.is_null()
        && matches!(
            kind,
            "Audio" | "Track" | "MusicTrack" | "MusicAlbum" | "AudioBook"
        )
        && let Some((Some(n), _)) = live
        && *n > 0
    {
        #[allow(clippy::cast_precision_loss)]
        let mut val = *n as f64;
        if val >= 10_000.0 {
            val /= 1000.0;
        }
        rate = json!(val);
    }

    let mut codec = map_str(item, "audioCodec").to_owned();
    if codec.is_empty()
        && let Some((_, live_codec)) = live
    {
        codec.clone_from(live_codec);
    }
    let codec_val = if codec.is_empty() {
        Value::Null
    } else {
        Value::String(codec)
    };
    (rate, codec_val)
}

fn build_export_row(
    item: &Map<String, Value>,
    active: &HashMap<(String, String, String), (Option<i64>, String)>,
) -> Map<String, Value> {
    let key = (
        map_str(item, "serverId").to_owned(),
        map_str(item, "userId").to_owned(),
        map_str(item, "mediaId").to_owned(),
    );
    let (rate, codec_val) = resolve_export_audio(item, active.get(&key));
    let get_or_null = |k: &str| item.get(k).cloned().unwrap_or(Value::Null);
    let fallback_str = |k: &str, def: &str| {
        Value::String(first_non_empty(&[
            item.get(k).and_then(Value::as_str),
            Some(def),
        ]))
    };

    let mut row = Map::with_capacity(17);
    row.insert("id".to_owned(), get_or_null("id"));
    row.insert("startedAt".to_owned(), get_or_null("startedAt"));
    row.insert("user".to_owned(), fallback_str("username", "Unknown"));
    row.insert("mediaTitle".to_owned(), fallback_str("title", "Unknown"));
    row.insert("mediaType".to_owned(), fallback_str("type", "Unknown"));
    row.insert(
        "clientName".to_owned(),
        Value::String(map_str(item, "clientName").to_owned()),
    );
    row.insert(
        "deviceName".to_owned(),
        Value::String(map_str(item, "deviceName").to_owned()),
    );
    row.insert(
        "ipAddress".to_owned(),
        Value::String(map_str(item, "ipAddress").to_owned()),
    );
    row.insert(
        "country".to_owned(),
        Value::String(map_str(item, "country").to_owned()),
    );
    row.insert(
        "playMethod".to_owned(),
        fallback_str("playMethod", "DirectPlay"),
    );
    row.insert(
        "eventSource".to_owned(),
        fallback_str("eventSource", "playback"),
    );
    row.insert(
        "durationWatchedSeconds".to_owned(),
        get_or_null("durationWatched"),
    );
    row.insert(
        "resolution".to_owned(),
        Value::String(map_str(item, "resolution").to_owned()),
    );
    row.insert("audioBitrateKbps".to_owned(), rate);
    row.insert("audioCodec".to_owned(), codec_val);
    row.insert("audioLanguage".to_owned(), get_or_null("audioLanguage"));
    row.insert("subtitleCodec".to_owned(), get_or_null("subtitleCodec"));
    row
}

fn render_history_csv(exported: &[Map<String, Value>]) -> String {
    const HEADERS: [&str; 17] = [
        "Id",
        "Date",
        "User",
        "Media Title",
        "Media Type",
        "Client",
        "Device",
        "IP Address",
        "Country",
        "Play Method",
        "Event Source",
        "Duration (s)",
        "Resolution",
        "Audio Bitrate (kbps)",
        "Audio Codec",
        "Audio Language",
        "Subtitle Codec",
    ];
    const KEYS: [&str; 17] = [
        "id",
        "startedAt",
        "user",
        "mediaTitle",
        "mediaType",
        "clientName",
        "deviceName",
        "ipAddress",
        "country",
        "playMethod",
        "eventSource",
        "durationWatchedSeconds",
        "resolution",
        "audioBitrateKbps",
        "audioCodec",
        "audioLanguage",
        "subtitleCodec",
    ];

    let mut out = String::with_capacity(exported.len() * 128 + 256);
    push_csv_row(&mut out, HEADERS.iter().copied());

    for item in exported {
        let fields: Vec<String> = KEYS
            .iter()
            .map(|key| {
                let Some(val) = item.get(*key).filter(|v| !v.is_null()) else {
                    return String::new();
                };
                let raw = match val {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => format_csv_number(n),
                    other => other.to_string(),
                };
                let trimmed = raw.trim_start_matches([' ', '\t', '\r', '\n']);
                if trimmed.starts_with(['=', '+', '@', '-']) {
                    format!("'{raw}")
                } else {
                    raw
                }
            })
            .collect();
        push_csv_row(&mut out, fields.iter().map(String::as_str));
    }
    out
}

fn format_csv_number(num: &serde_json::Number) -> String {
    if let Some(i) = num.as_i64() {
        return i.to_string();
    }
    if let Some(f) = num.as_f64()
        && f.fract() == 0.0
    {
        #[allow(clippy::cast_possible_truncation)]
        return (f as i64).to_string();
    }
    num.to_string()
}

fn push_csv_row<'a>(out: &mut String, fields: impl IntoIterator<Item = &'a str>) {
    for (idx, field) in fields.into_iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        if field.contains([',', '"', '\n', '\r']) {
            out.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    out.push('"');
                }
                out.push(ch);
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}
