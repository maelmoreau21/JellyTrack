//! Plugin health diagnostics (`GET /api/admin/plugin/health`).

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use jellytrack_db::{Database, api_time, format_utc, parse_time};
use jellytrack_plugin::normalize_telemetry;
use serde_json::{Map, Value, json};

use crate::responses::{json_response, server_error};
use crate::routes::admin::health::compare::{average_kbps, load_stream_totals};
use crate::routes::admin::health::{SPACED_TIME, admin_recovery_bind};
use crate::routes::admin::security::resolve_plugin_timeout;
use crate::state::AppState;

type PluginSummaryRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// `GET /api/admin/plugin/health`
pub async fn get_plugin_health(State(state): State<AppState>) -> Response {
    let db = &state.db;
    let timeout = resolve_plugin_timeout(db).await.as_secs_f64();
    let day = Utc::now() - ChronoDuration::days(1);
    #[allow(clippy::cast_possible_truncation)]
    let stale_before = Utc::now() - ChronoDuration::seconds(timeout as i64);

    let ((mut plugin, gap_sec), pings, failures, monitor_errors, streams, telemetry) = tokio::join!(
        plugin_summary(db),
        fetch_pings(db, day),
        fetch_failures(db, day),
        count_monitor_errors(db, day),
        load_stream_totals(db, None, stale_before),
        fetch_telemetry_settings(db),
    );
    let Ok(pings) = pings else {
        return server_error("Impossible de lire les heartbeats.");
    };
    let Ok(failures) = failures else {
        return server_error("Impossible de lire les erreurs plugin.");
    };
    let Ok((active, transcodes, stale_streams, avg_bitrate)) = streams else {
        return server_error("Impossible de lire les flux plugin.");
    };

    let heartbeat = HeartbeatSeries::from_pings(&pings);
    let reported = |key: &str| {
        heartbeat
            .last_details
            .get(key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let healthy = gap_sec.is_some_and(|gap| gap >= 0.0 && gap <= timeout);
    plugin.insert("connected".to_owned(), Value::Bool(healthy));
    for (key, source) in [
        ("jellyfinVersion", "jellyfinVersion"),
        ("schemaVersion", "eventSchemaVersion"),
        ("transport", "transport"),
    ] {
        plugin.insert(key.to_owned(), reported(source));
    }

    let count = pings.len();
    json_response(
        StatusCode::OK,
        &json!({
            "healthy": healthy,
            "lastSeen": plugin.get("lastSeen").cloned(),
            "version": plugin.get("version").cloned(),
            "plugin": plugin,
            "heartbeat": {
                "gapSec": gap_sec,
                "count24h": count,
                "intervalP50Sec": heartbeat.median,
                "intervalP95Sec": percentile(&heartbeat.intervals, 0.95),
                "jitterP95Sec": percentile(&heartbeat.jitters(), 0.95),
                "intervalSeries24h": heartbeat.sampled_series(),
            },
            "thresholdDefaults": threshold_defaults(timeout),
            "pluginReportedMetrics": {
                "queueDepth": reported("queueDepth"),
                "retries": reported("retries"),
                "lastHttpCode": reported("lastHttpCode"),
                "coalescedProgressEvents": reported("coalescedProgressEvents"),
                "note": "Metrics are reported by the plugin when available.",
            },
            "ingestion": ingestion_summary(count, &failures, monitor_errors),
            "recentFailures": failures
                .into_iter()
                .take(20)
                .map(|(action, ip, created)| json!({
                    "action": action,
                    "ipAddress": ip,
                    "createdAt": api_time(created),
                }))
                .collect::<Vec<_>>(),
            "streams": {
                "active": active,
                "transcodes": transcodes,
                "stale": stale_streams,
                "avgBitrateKbps": avg_bitrate.map(average_kbps),
            },
            "generatedAt": format_utc(Utc::now()),
            "telemetrySettings": normalize_telemetry(telemetry.as_ref()),
        }),
    )
}

/// Intervals between the heartbeats of the last 24 hours.
struct HeartbeatSeries {
    /// Arrival time of each heartbeat after the first one.
    timestamps: Vec<String>,
    /// Seconds since the previous heartbeat, matching `timestamps`.
    intervals: Vec<f64>,
    median: Option<f64>,
    last_details: Map<String, Value>,
}

impl HeartbeatSeries {
    fn from_pings(pings: &[(String, String)]) -> Self {
        let mut timestamps = Vec::new();
        let mut intervals = Vec::new();
        let mut previous: Option<DateTime<Utc>> = None;
        for (created, _) in pings {
            let Ok(at) = parse_time(created) else {
                continue;
            };
            if let Some(previous) = previous {
                #[allow(clippy::cast_precision_loss)]
                intervals.push((at - previous).num_milliseconds() as f64 / 1000.0);
                timestamps.push(format_utc(at));
            }
            previous = Some(at);
        }
        let last_details = pings
            .iter()
            .rev()
            .find_map(|(_, raw)| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        Self {
            timestamps,
            median: percentile(&intervals, 0.50),
            intervals,
            last_details,
        }
    }

    fn jitters(&self) -> Vec<f64> {
        let median = self.median.unwrap_or_default();
        self.intervals
            .iter()
            .map(|seconds| (seconds - median).abs())
            .collect()
    }

    /// Returns at most about 240 chart points, always including the latest one.
    fn sampled_series(&self) -> Vec<Value> {
        let step = self.intervals.len().div_ceil(240).max(1);
        let last = self.intervals.len().saturating_sub(1);
        self.timestamps
            .iter()
            .zip(&self.intervals)
            .zip(self.jitters())
            .enumerate()
            .filter(|(idx, _)| idx % step == 0 || *idx == last)
            .map(|(_, ((timestamp, interval), jitter))| {
                json!({
                    "timestamp": timestamp,
                    "intervalSec": interval,
                    "jitterSec": jitter,
                })
            })
            .collect()
    }
}

fn threshold_defaults(timeout: f64) -> Value {
    let gap_warning = positive_env("PLUGIN_HEALTH_GAP_WARNING_SEC", timeout.round().max(60.0));
    let gap_critical = positive_env(
        "PLUGIN_HEALTH_GAP_CRITICAL_SEC",
        (timeout * 1.5).round().max(gap_warning + 1.0),
    )
    .max(gap_warning + 1.0);
    let jitter_warning = positive_env(
        "PLUGIN_HEALTH_JITTER_WARNING_SEC",
        (timeout * 0.3).round().max(30.0),
    );
    let jitter_critical = positive_env(
        "PLUGIN_HEALTH_JITTER_CRITICAL_SEC",
        (timeout * 0.5).round().max(jitter_warning + 1.0),
    )
    .max(jitter_warning + 0.1);
    json!({
        "gapWarningSec": gap_warning,
        "gapCriticalSec": gap_critical,
        "jitterWarningSec": jitter_warning,
        "jitterCriticalSec": jitter_critical,
    })
}

fn ingestion_summary(
    pings: usize,
    failures: &[(String, String, String)],
    monitor_errors: i64,
) -> Value {
    let count = |name: &str| {
        failures
            .iter()
            .filter(|(action, ..)| action.strip_prefix("plugin.events.") == Some(name))
            .count()
    };
    json!({
        "successEstimate24h": pings,
        "failureCount24h": failures.len(),
        "unauthorized24h": count("unauthorized"),
        "rateLimited24h": count("rate_limited"),
        "invalidPayload24h": count("invalid_payload"),
        "monitorErrors24h": monitor_errors,
        "successRate24h": Value::Null,
        "observabilityNote": "Not all plugin requests have persisted ingestion counters; success rate unavailable.",
    })
}

async fn fetch_pings(
    db: &Database,
    since: DateTime<Utc>,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    let sql = admin_recovery_bind(
        r#"SELECT CAST("createdAt" AS TEXT), COALESCE(CAST("details" AS TEXT),'{}')
           FROM "SystemHealthEvent"
           WHERE "kind"='monitor_ping' AND REPLACE("createdAt",'T',' ') >= ?
           ORDER BY "createdAt""#,
        db.driver(),
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(since.format(SPACED_TIME).to_string())
                .fetch_all(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(since)
                .fetch_all(pool)
                .await
        }
    }
}

/// Lists refused plugin requests as `(action, ip address, time)`, latest first.
async fn fetch_failures(
    db: &Database,
    since: DateTime<Utc>,
) -> Result<Vec<(String, String, String)>, sqlx::Error> {
    let sql = admin_recovery_bind(
        r#"SELECT "action", COALESCE("ipAddress",''), CAST("createdAt" AS TEXT)
           FROM "AdminAuditLog"
           WHERE REPLACE("createdAt",'T',' ') >= ?
             AND "action" IN ('plugin.events.unauthorized','plugin.events.rate_limited','plugin.events.payload_too_large','plugin.events.invalid_payload','plugin.events.invalid_content_type')
           ORDER BY "createdAt" DESC"#,
        db.driver(),
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(since.format(SPACED_TIME).to_string())
                .fetch_all(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(since)
                .fetch_all(pool)
                .await
        }
    }
}

async fn count_monitor_errors(db: &Database, since: DateTime<Utc>) -> i64 {
    let sql = admin_recovery_bind(
        r#"SELECT COUNT(*) FROM "SystemHealthEvent" WHERE "source"='monitor' AND "kind" LIKE '%error%' AND REPLACE("createdAt",'T',' ') >= ?"#,
        db.driver(),
    );
    let count = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(since.format(SPACED_TIME).to_string())
                .fetch_one(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(since)
                .fetch_one(pool)
                .await
        }
    };
    count.unwrap_or(0)
}

async fn fetch_telemetry_settings(db: &Database) -> Option<Map<String, Value>> {
    let sql = r#"SELECT CAST("pluginTelemetrySettings" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok()?,
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok()?,
    };
    serde_json::from_str(&raw.flatten()?).ok()
}

async fn plugin_summary(db: &Database) -> (Map<String, Value>, Option<f64>) {
    let sql = r#"SELECT CAST("pluginLastSeen" AS TEXT), "pluginVersion", "pluginServerName", "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#;
    let row: Option<PluginSummaryRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let (last_seen, version, server, api_key) = row.unwrap_or((None, None, None, None));
    let clean = |o: Option<String>| o.filter(|s| !s.is_empty());
    let last_seen_clean = clean(last_seen);

    let gap_sec = last_seen_clean
        .as_deref()
        .and_then(|s| parse_time(s).ok())
        .map(|ts| {
            #[allow(clippy::cast_precision_loss)]
            let secs = (Utc::now() - ts).num_milliseconds() as f64 / 1000.0;
            secs.round()
        });

    let mut map = Map::new();
    map.insert("connected".to_owned(), Value::Bool(false));
    map.insert(
        "lastSeen".to_owned(),
        last_seen_clean.map_or(Value::Null, |raw| Value::String(api_time(raw))),
    );
    map.insert(
        "version".to_owned(),
        clean(version).map_or(Value::Null, Value::String),
    );
    map.insert(
        "serverName".to_owned(),
        clean(server).map_or(Value::Null, Value::String),
    );
    map.insert(
        "hasApiKey".to_owned(),
        Value::Bool(api_key.as_deref().is_some_and(|k| !k.is_empty())),
    );
    map.insert(
        "endpoint".to_owned(),
        Value::String("/api/plugin/events".to_owned()),
    );
    (map, gap_sec)
}

fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let raw_idx = ((sorted.len() as f64) * p).ceil() as usize;
    let idx = raw_idx.saturating_sub(1).min(sorted.len() - 1);
    Some((sorted[idx] * 100.0).round() / 100.0)
}

fn positive_env(key: &str, fallback: f64) -> f64 {
    std::env::var(key)
        .ok()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(fallback)
}
