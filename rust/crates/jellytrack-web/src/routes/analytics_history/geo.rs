//! Geographic playback statistics handler (`GET /api/geo-stats`).
//!
//! Mirrors Go's `internal/api/geo_recovery.go`.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::SecondsFormat;
use jellytrack_auth::AdminPrincipal;
use jellytrack_core::geoip::{GeoLocationKind, Resolver as GeoIpResolver};
use jellytrack_db::{Database, parse_time};
use serde::Serialize;
use serde_json::json;

use crate::responses::{json_error, json_response};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct GeoLocationEntry {
    country: String,
    city: String,
    sessions: i64,
    last_seen: String,
    kind: &'static str,
}

#[derive(Debug, Serialize)]
struct GeoCountrySummary {
    name: String,
    sessions: i64,
    cities: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveGeoLocation {
    country: String,
    city: String,
    kind: &'static str,
    username: String,
    media_title: String,
}

type GeoHistoryRow = (String, String, String, i64, String);

/// `GET /api/geo-stats` (admin-protected).
pub async fn geo_stats_handler(State(state): State<AppState>, _admin: AdminPrincipal) -> Response {
    let path = std::env::var("GEOIP_DATABASE_PATH")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| state.config.geoip_database_path.clone());
    let (resolver, lookup_err) = GeoIpResolver::open_or_empty(&path);

    let (rows_res, live_locations) = tokio::join!(
        query_geo_history(&state.db),
        query_live_geo_locations(&state.db, &resolver),
    );
    let Ok(rows) = rows_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur de lecture géographique.",
        );
    };

    let payload = build_geo_payload(rows, &resolver, lookup_err.is_none(), &live_locations);
    json_response(StatusCode::OK, &payload)
}

async fn query_geo_history(db: &Database) -> Result<Vec<GeoHistoryRow>, sqlx::Error> {
    let sql = r#"SELECT COALESCE("country",''), COALESCE("city",''), COALESCE("ipAddress",''), COUNT(*), COALESCE(CAST(MAX("startedAt") AS TEXT), '') FROM "PlaybackHistory" GROUP BY "country","city","ipAddress""#;
    match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await,
    }
}

fn build_geo_payload(
    rows: Vec<GeoHistoryRow>,
    resolver: &GeoIpResolver,
    geoip_available: bool,
    live_locations: &[LiveGeoLocation],
) -> serde_json::Value {
    let mut groups: HashMap<String, GeoLocationEntry> = HashMap::new();
    let (mut local, mut missing, mut total) = (0_i64, 0_i64, 0_i64);

    for (raw_country, raw_city, address, count, mut last) in rows {
        total += count;
        if let Ok(seen) = parse_time(&last) {
            last = seen.to_rfc3339_opts(SecondsFormat::Secs, true);
        }
        let loc = resolver.recorded(&raw_country, &raw_city, &address);
        match loc.kind {
            GeoLocationKind::Local => local += count,
            GeoLocationKind::Missing => missing += count,
            GeoLocationKind::Located => {}
        }
        let kind_str = loc.kind.as_str();
        let key = format!("{kind_str}\0{}\0{}", loc.country, loc.city);
        let entry = groups.entry(key).or_insert_with(|| GeoLocationEntry {
            country: loc.country,
            city: loc.city,
            sessions: 0,
            last_seen: String::new(),
            kind: kind_str,
        });
        entry.sessions += count;
        if last > entry.last_seen {
            entry.last_seen = last;
        }
    }

    let mut locations: Vec<GeoLocationEntry> = groups.into_values().collect();
    let mut countries: HashMap<String, i64> = HashMap::new();
    for entry in &locations {
        if entry.kind == "located" && !entry.country.is_empty() {
            *countries.entry(entry.country.clone()).or_insert(0) += entry.sessions;
        }
    }
    locations.sort_by(|a, b| {
        b.sessions.cmp(&a.sessions).then_with(|| {
            (a.kind, a.country.as_str(), a.city.as_str()).cmp(&(
                b.kind,
                b.country.as_str(),
                b.city.as_str(),
            ))
        })
    });

    let mut country_list: Vec<GeoCountrySummary> = countries
        .into_iter()
        .map(|(country, sessions)| {
            let mut cities = Vec::new();
            for entry in &locations {
                if entry.kind == "located"
                    && entry.country == country
                    && !entry.city.is_empty()
                    && cities.len() < 5
                {
                    cities.push(entry.city.clone());
                }
            }
            GeoCountrySummary {
                name: country,
                sessions,
                cities,
            }
        })
        .collect();
    country_list.sort_by(|a, b| {
        b.sessions
            .cmp(&a.sessions)
            .then_with(|| a.name.cmp(&b.name))
    });

    let message = if !geoip_available && missing > 0 {
        "Base GeoIP absente ou illisible : les IP publiques sans localisation enregistrée ne peuvent pas être situées. Les connexions locales sont distinguées."
    } else {
        ""
    };

    json!({
        "locations": locations,
        "countries": country_list,
        "liveLocations": live_locations,
        "localSessions": local,
        "unlocatedSessions": missing,
        "totalSessions": total,
        "geoipAvailable": geoip_available,
        "message": message,
    })
}

async fn query_live_geo_locations(db: &Database, resolver: &GeoIpResolver) -> Vec<LiveGeoLocation> {
    let sql = r#"SELECT COALESCE(s."country",''), COALESCE(s."city",''), COALESCE(s."ipAddress",''), COALESCE(u."username",''), COALESCE(m."title",'') FROM "ActiveStream" s LEFT JOIN "User" u ON u."id"=s."userId" AND u."serverId"=s."serverId" LEFT JOIN "Media" m ON m."id"=s."mediaId" AND m."serverId"=s."serverId""#;
    let rows: Vec<(String, String, String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    rows.into_iter()
        .map(|(country, city, address, username, media_title)| {
            let loc = resolver.recorded(&country, &city, &address);
            LiveGeoLocation {
                country: loc.country,
                city: loc.city,
                kind: loc.kind.as_str(),
                username,
                media_title,
            }
        })
        .collect()
}
