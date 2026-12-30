//! Admin health orphan playbacks, 14-day anomaly timeline, recent health
//! events, and security anomaly alerts.

use std::collections::HashMap;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use jellytrack_db::{Database, api_time, format_utc, parse_time};
use serde_json::{Value, json};

use crate::routes::admin::health::admin_recovery_bind;

type OrphanPlaybackRow = (String, String, i64, String, String, String);
type HealthEventRow = (String, String, String, String);
type RecentHealthEventRow = (String, String, String, String, String, String);
type SharingAlertRow = (String, String, String, String);
type CorruptAlertRow = (String, String, i64, String);

/// Every play of the last day that shows who streamed from which address.
const SHARING_SQL: &str = r#"SELECT p."userId", COALESCE(u."username",'Utilisateur'), p."ipAddress", CAST(p."startedAt" AS TEXT)
    FROM "PlaybackHistory" p
    LEFT JOIN "User" u ON u."id"=p."userId"
    WHERE p."startedAt" >= ?
      AND p."userId" IS NOT NULL
      AND p."ipAddress" IS NOT NULL
      AND p."ipAddress" <> ''
    ORDER BY p."startedAt" DESC"#;
/// Media abandoned within 15 seconds by at least three viewers in a week.
const CORRUPT_SQL: &str = r#"SELECT p."mediaId", COALESCE(m."title",'Média inconnu'), CAST(COUNT(DISTINCT p."userId") AS BIGINT), CAST(MAX(p."startedAt") AS TEXT)
    FROM "PlaybackHistory" p
    LEFT JOIN "Media" m ON m."id"=p."mediaId"
    WHERE p."startedAt" >= ?
      AND p."durationWatched" <= 15
      AND p."userId" IS NOT NULL
      AND p."mediaId" <> ''
    GROUP BY p."mediaId", m."title"
    HAVING COUNT(DISTINCT p."userId") >= 3"#;

struct SharedAlertInfo {
    name: String,
    date: String,
    ips: Vec<String>,
}

pub(super) async fn fetch_orphan_playbacks(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let sql = r#"SELECT p."id", CAST(p."startedAt" AS TEXT), CAST(COALESCE(p."durationWatched",0) AS BIGINT),
                        COALESCE(u."username",'Utilisateur Supprimé'),
                        COALESCE(m."title",'Média inconnu'),
                        COALESCE(m."collectionType",m."type",'?')
                 FROM "PlaybackHistory" p
                 LEFT JOIN "User" u ON u."id"=p."userId"
                 LEFT JOIN "Media" m ON m."id"=p."mediaId"
                 WHERE p."endedAt" IS NULL
                   AND NOT EXISTS(
                       SELECT 1 FROM "ActiveStream" a
                       WHERE a."serverId"=p."serverId"
                         AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND a."userId"=p."userId" AND a."mediaId"=p."mediaId"))
                   )
                 ORDER BY p."startedAt" DESC
                 LIMIT 20"#;

    let rows: Vec<OrphanPlaybackRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(|(id, started, duration, user, title, library)| {
            json!({
                "id": id,
                "startedAt": api_time(started),
                "durationWatched": duration,
                "username": user,
                "mediaTitle": title,
                "library": library,
            })
        })
        .collect())
}

pub(super) async fn build_anomaly_timeline(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let today = Utc::now().date_naive();
    let start_date = today - ChronoDuration::days(13);
    let Some(start_naive) = start_date.and_hms_opt(0, 0, 0) else {
        return Ok(Vec::new());
    };
    let start_dt = DateTime::<Utc>::from_naive_utc_and_offset(start_naive, Utc);
    let start_str = start_dt.format("%Y-%m-%d %H:%M:%S").to_string();

    let mut day_keys: Vec<(String, String)> = Vec::with_capacity(14);
    let mut counters: HashMap<String, [i64; 4]> = HashMap::with_capacity(14);
    for i in 0..14 {
        let day = start_date + ChronoDuration::days(i);
        let iso = day.format("%Y-%m-%d").to_string();
        let label = day.format("%d/%m").to_string();
        counters.insert(iso.clone(), [0, 0, 0, 0]);
        day_keys.push((iso, label));
    }

    let sql = admin_recovery_bind(
        r#"SELECT "source", "kind", COALESCE(CAST("details" AS TEXT),'{}'), CAST("createdAt" AS TEXT)
           FROM "SystemHealthEvent"
           WHERE REPLACE("createdAt",'T',' ') >= ?
           ORDER BY "createdAt" DESC"#,
        db.driver(),
    );
    let rows: Vec<HealthEventRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(&start_str)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(start_dt)
                .fetch_all(pool)
                .await?
        }
    };

    for (source, kind, detail, created) in rows {
        let Ok(ts) = parse_time(&created) else {
            continue;
        };
        let key_day = ts.format("%Y-%m-%d").to_string();
        let Some(slot) = counters.get_mut(&key_day) else {
            continue;
        };

        let details: Value = serde_json::from_str(&detail).unwrap_or(Value::Null);
        let count = details
            .get("count")
            .and_then(Value::as_i64)
            .filter(|&n| n > 0)
            .unwrap_or(1);

        let kind_lower = kind.to_ascii_lowercase();
        let is_cleanup = [
            "ghost",
            "orphan",
            "open-playback",
            "cleanup",
            "clean",
            "prune",
            "purge",
        ]
        .iter()
        .any(|needle| kind_lower.contains(needle));

        if is_cleanup {
            slot[3] += count;
        } else if kind_lower.contains("error") {
            match source.as_str() {
                "monitor" => slot[0] += count,
                "sync" => slot[1] += count,
                "backup" => slot[2] += count,
                _ => {}
            }
        }
    }

    let timeline = day_keys
        .into_iter()
        .map(|(iso, label)| {
            let [mon, sync, bkp, clean] = counters.get(&iso).copied().unwrap_or([0; 4]);
            json!({
                "day": label,
                "monitorErrors": mon,
                "syncErrors": sync,
                "backupErrors": bkp,
                "cleanupOps": clean,
            })
        })
        .collect();
    Ok(timeline)
}

pub(super) async fn fetch_recent_health_events(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let sql = r#"SELECT "id", "source", "kind", "message", COALESCE(CAST("details" AS TEXT),'{}'), CAST("createdAt" AS TEXT)
                 FROM "SystemHealthEvent"
                 ORDER BY "createdAt" DESC
                 LIMIT 20"#;
    let rows: Vec<RecentHealthEventRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(|(id, source, kind, message, raw_details, created_at)| {
            let details: Value = serde_json::from_str(&raw_details).unwrap_or(Value::Null);
            json!({
                "id": id,
                "source": source,
                "kind": kind,
                "message": message,
                "details": details,
                "createdAt": api_time(created_at),
            })
        })
        .collect())
}

pub(super) async fn fetch_security_alerts(db: &Database) -> Result<Vec<Value>, sqlx::Error> {
    let (sharing_rows, corrupt_rows) = query_security_alert_rows(db).await?;

    let mut alerts = Vec::new();
    let mut users: HashMap<String, SharedAlertInfo> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for (id, name, ip, date) in sharing_rows {
        let entry = users.entry(id.clone()).or_insert_with(|| {
            order.push(id);
            SharedAlertInfo {
                name,
                date,
                ips: Vec::new(),
            }
        });
        if !entry.ips.contains(&ip) {
            entry.ips.push(ip);
        }
    }

    for id in order {
        if let Some(info) = users.get(&id)
            && info.ips.len() > 1
        {
            let shown = &info.ips[..info.ips.len().min(3)];
            alerts.push(json!({
                "id": format!("sharing_{id}"),
                "type": "account_sharing",
                "severity": "warning",
                "title": format!("Double localisation : {}", info.name),
                "description": format!(
                    "Utilisé depuis {} adresses IP distinctes ({}) au cours des 24 dernières heures.",
                    info.ips.len(),
                    shown.join(", ")
                ),
                "timestamp": api_time(info.date.clone()),
                "metadata": {
                    "username": info.name,
                    "ipCount": info.ips.len(),
                    "addresses": shown,
                },
            }));
        }
    }

    for (id, title, count, date) in corrupt_rows {
        alerts.push(json!({
            "id": format!("corrupt_{id}"),
            "type": "corrupted_media",
            "severity": "critical",
            "title": format!("Fichier potentiellement corrompu : {title}"),
            "description": format!(
                "Fermé après moins de 15s par {count} spectateurs différents. Vérifiez l'encodage du fichier."
            ),
            "timestamp": api_time(date),
            "metadata": {
                "title": title,
                "userCount": count,
            },
        }));
    }

    alerts.truncate(10);
    Ok(alerts)
}

async fn query_security_alert_rows(
    db: &Database,
) -> Result<(Vec<SharingAlertRow>, Vec<CorruptAlertRow>), sqlx::Error> {
    let day_dt = Utc::now() - ChronoDuration::days(1);
    let day_str = format_utc(day_dt);
    let week_dt = Utc::now() - ChronoDuration::days(7);
    let week_str = format_utc(week_dt);

    let sharing_sql = db.bind(SHARING_SQL);
    let corrupt_sql = db.bind(CORRUPT_SQL);

    tokio::try_join!(
        async {
            match db {
                Database::Sqlite(pool) => {
                    sqlx::query_as(sqlx::AssertSqlSafe(&*sharing_sql))
                        .bind(&day_str)
                        .fetch_all(pool)
                        .await
                }
                Database::Postgres(pool) => {
                    sqlx::query_as(sqlx::AssertSqlSafe(&*sharing_sql))
                        .bind(day_dt)
                        .fetch_all(pool)
                        .await
                }
            }
        },
        async {
            match db {
                Database::Sqlite(pool) => {
                    sqlx::query_as(sqlx::AssertSqlSafe(&*corrupt_sql))
                        .bind(&week_str)
                        .fetch_all(pool)
                        .await
                }
                Database::Postgres(pool) => {
                    sqlx::query_as(sqlx::AssertSqlSafe(&*corrupt_sql))
                        .bind(week_dt)
                        .fetch_all(pool)
                        .await
                }
            }
        }
    )
}

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;
    use sqlx::Row as _;

    use super::{CORRUPT_SQL, SHARING_SQL};

    #[tokio::test]
    async fn alert_queries_only_read_recent_plays() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        for sql in [SHARING_SQL, CORRUPT_SQL] {
            let explain = format!("EXPLAIN QUERY PLAN {sql}");
            let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(&*explain))
                .bind("2026-01-01T00:00:00Z")
                .fetch_all(test_db.as_sqlite().unwrap())
                .await
                .unwrap()
                .iter()
                .map(|row| row.get("detail"))
                .collect();
            assert!(
                !plan.iter().any(|step| step.starts_with("SCAN p")),
                "{plan:?}"
            );
        }
    }
}
