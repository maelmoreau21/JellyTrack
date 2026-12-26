//! Security anomaly alerts (new country arrivals and hot public IP bursts) for history rows.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use chrono::{DateTime, Duration, Utc};
use jellytrack_db::{Database, format_utc, parse_time};
use serde_json::{Map, Value, json};

use crate::enrichment::map_str;

pub(super) struct HistoryAlertData {
    threshold: i64,
    grace: i64,
    first_countries: HashMap<(String, String), DateTime<Utc>>,
    hot_ips: HashMap<String, i64>,
}

pub(super) fn collect_alert_targets(items: &[Map<String, Value>]) -> (Vec<String>, Vec<String>) {
    let mut users = Vec::new();
    let mut ips = Vec::new();
    let mut seen_users = HashSet::new();
    let mut seen_ips = HashSet::new();

    for item in items {
        let user = map_str(item, "userId");
        if !user.is_empty() && seen_users.insert(user) {
            users.push(user.to_owned());
        }
        let ip = map_str(item, "ipAddress");
        if is_public_alert_ip(ip) && seen_ips.insert(ip) {
            ips.push(ip.to_owned());
        }
    }
    (users, ips)
}

pub(super) async fn load_alert_data(
    db: &Database,
    users: &[String],
    ips: &[String],
) -> Result<HistoryAlertData, sqlx::Error> {
    let (threshold, window, grace) = load_alert_thresholds(db).await;
    let (first_countries, hot_ips) = tokio::try_join!(
        fetch_first_countries(db, users),
        fetch_hot_ips(db, ips, window, threshold),
    )?;
    Ok(HistoryAlertData {
        threshold,
        grace,
        first_countries,
        hot_ips,
    })
}

pub(super) fn apply_history_alerts(
    items: &mut [Map<String, Value>],
    data: HistoryAlertData,
) -> (i64, Vec<Value>) {
    let mut new_country_count = 0_i64;
    let grace_dur = Duration::minutes(data.grace);
    for item in items.iter_mut() {
        let mut flags: Vec<Value> = Vec::new();
        let user = map_str(item, "userId");
        let country = map_str(item, "country");
        let started_str = map_str(item, "startedAt");
        if !user.is_empty()
            && !country.is_empty()
            && let Some(&first_seen) = data
                .first_countries
                .get(&(user.to_owned(), country.to_owned()))
            && let Ok(started) = parse_time(started_str)
            && (started - first_seen).abs() <= grace_dur
        {
            flags.push(Value::String("new_country".to_owned()));
            new_country_count += 1;
        }
        let ip = map_str(item, "ipAddress");
        if data.hot_ips.get(ip).copied().unwrap_or(0) >= data.threshold {
            flags.push(Value::String("ip_burst".to_owned()));
        }
        item.insert("anomalyFlags".to_owned(), Value::Array(flags));
    }

    let mut top: Vec<(String, i64)> = data.hot_ips.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(3);
    let top_values = top
        .into_iter()
        .map(|(ip, attempts)| json!({ "ipAddress": ip, "attempts": attempts }))
        .collect();

    (new_country_count, top_values)
}

async fn fetch_first_countries(
    db: &Database,
    users: &[String],
) -> Result<HashMap<(String, String), DateTime<Utc>>, sqlx::Error> {
    let mut first_countries = HashMap::new();
    if users.is_empty() {
        return Ok(first_countries);
    }
    let marks = vec!["?"; users.len()].join(",");
    let sql = db.bind(format!(
        r#"SELECT "userId", "country", CAST(MIN("startedAt") AS TEXT) FROM "PlaybackHistory" WHERE "userId" IN ({marks}) AND "country" IS NOT NULL AND "country"<>'Unknown' GROUP BY "userId","country""#
    ));
    let rows: Vec<(String, String, String)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for u in users {
                q = q.bind(u);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for u in users {
                q = q.bind(u);
            }
            q.fetch_all(pool).await?
        }
    };
    for (user, country, first_str) in rows {
        if let Ok(dt) = parse_time(&first_str) {
            first_countries.insert((user, country), dt);
        }
    }
    Ok(first_countries)
}

async fn fetch_hot_ips(
    db: &Database,
    ips: &[String],
    window: i64,
    threshold: i64,
) -> Result<HashMap<String, i64>, sqlx::Error> {
    let mut hot_ips = HashMap::new();
    if ips.is_empty() {
        return Ok(hot_ips);
    }
    let marks = vec!["?"; ips.len()].join(",");
    let since = Utc::now() - Duration::minutes(window);
    let date_cmp = if db.is_postgres() {
        r#""startedAt">=?"#
    } else {
        r#"datetime("startedAt")>=datetime(?)"#
    };
    let sql = db.bind(format!(
        r#"SELECT "ipAddress", COUNT(*) FROM "PlaybackHistory" WHERE "ipAddress" IN ({marks}) AND {date_cmp} GROUP BY "ipAddress""#
    ));
    let rows: Vec<(String, i64)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for ip in ips {
                q = q.bind(ip);
            }
            q.bind(format_utc(since)).fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for ip in ips {
                q = q.bind(ip);
            }
            q.bind(since).fetch_all(pool).await?
        }
    };
    for (ip, cnt) in rows {
        if cnt >= threshold {
            hot_ips.insert(ip, cnt);
        }
    }
    Ok(hot_ips)
}

async fn load_alert_thresholds(db: &Database) -> (i64, i64, i64) {
    let (mut threshold, mut window, mut grace) = (50_i64, 1440_i64, 5_i64);
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some(raw_str) = raw else {
        return (threshold, window, grace);
    };
    let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&raw_str) else {
        return (threshold, window, grace);
    };
    let source = stored
        .get("smartSecurityThresholds")
        .and_then(Value::as_object)
        .unwrap_or(&stored);
    for (key, value) in source {
        let Some(n) = value.as_f64() else {
            continue;
        };
        if n < 1.0 {
            continue;
        }
        #[allow(clippy::cast_possible_truncation)]
        let int_val = n as i64;
        match key.as_str() {
            "ipAttemptThreshold" => threshold = int_val,
            "ipWindowMinutes" => window = int_val,
            "newCountryGraceMinutes" => grace = int_val,
            _ => {}
        }
    }
    (threshold, window, grace)
}

fn is_public_alert_ip(raw: &str) -> bool {
    let Ok(parsed) = raw.parse::<IpAddr>() else {
        return false;
    };
    let normalized = match parsed {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    };
    match normalized {
        IpAddr::V4(v4) => {
            !v4.is_private() && !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified()
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            let unique_local = (first & 0xfe00) == 0xfc00;
            let link_local = (first & 0xffc0) == 0xfe80;
            !unique_local && !v6.is_loopback() && !link_local && !v6.is_unspecified()
        }
    }
}
