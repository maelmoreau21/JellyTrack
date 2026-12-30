//! Dynamic scheduler planning and timezone-aware due checks.

use chrono::{DateTime, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use jellytrack_core::config::location_name;
use jellytrack_db::Database;
use serde_json::Value;

use super::SchedulerConfig;

/// Live scheduling plan loaded from `GlobalSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planning {
    /// Effective interval configuration.
    pub config: SchedulerConfig,
    /// Configured hour of day (`0..=23`) for daily/multi-day syncs.
    pub sync_hour: i32,
    /// Configured minute of hour (`0..=59`) for syncs and integrity checks.
    pub sync_minute: i32,
    /// Configured hour of day (`0..=23`) for daily/multi-day backups.
    pub backup_hour: i32,
    /// Configured minute of hour (`0..=59`) for backups.
    pub backup_minute: i32,
}

impl Planning {
    /// Builds a default plan from `config` with midnight (`00:00`) anchor times.
    pub fn from_config(config: SchedulerConfig) -> Self {
        Self {
            config: config.normalized(),
            sync_hour: 0,
            sync_minute: 0,
            backup_hour: 0,
            backup_minute: 0,
        }
    }
}

/// Reads dynamic scheduler overrides from `GlobalSettings` so saved settings apply without restart.
///
/// An interval that is missing, invalid or out of range keeps its default: one bad value
/// must not stop every job, backups included.
pub async fn read_planning(db: &Database, base: &SchedulerConfig) -> Result<Planning, String> {
    let mut plan = Planning::from_config(base.clone());
    let sql = r#"SELECT CAST("resolutionThresholds" AS TEXT), "syncCronHour", "syncCronMinute", "backupCronHour", "backupCronMinute" FROM "GlobalSettings" WHERE "id"='global'"#;

    let row: Option<(Option<String>, i32, i32, i32, i32)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?,
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?,
    };

    let Some((raw_thresholds, sync_hour, sync_minute, backup_hour, backup_minute)) = row else {
        return Ok(plan);
    };
    plan.sync_hour = sync_hour;
    plan.sync_minute = sync_minute;
    plan.backup_hour = backup_hour;
    plan.backup_minute = backup_minute;

    if let Some(raw) = raw_thresholds.filter(|s| !s.trim().is_empty()) {
        let stored: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let intervals = stored["schedulerIntervals"].as_object();
        for (key, value) in intervals.into_iter().flatten() {
            let Some(value) = value.as_i64().and_then(|hours| i32::try_from(hours).ok()) else {
                continue;
            };
            match key.as_str() {
                "recentSyncEveryHours" if (1..=168).contains(&value) => {
                    plan.config.recent_sync_every_hours = value;
                }
                "fullSyncEveryHours" if (24..=168).contains(&value) && value % 24 == 0 => {
                    plan.config.full_sync_every_hours = value;
                }
                "backupEveryHours" if (1..=168).contains(&value) => {
                    plan.config.backup_every_hours = value;
                }
                "integrityCheckEveryHours" if (1..=168).contains(&value) => {
                    plan.config.integrity_check_every_hours = value;
                }
                "logRetentionDays" if (0..=365).contains(&value) => {
                    plan.config.log_retention_days = value;
                }
                _ => {}
            }
        }
    }

    Ok(plan)
}

/// Resolves the configured `TZ` IANA timezone, falling back to UTC.
pub fn configured_tz() -> Tz {
    let name = location_name();
    name.parse::<Tz>().unwrap_or(chrono_tz::UTC)
}

/// Evaluates whether a named scheduled job is due at `now_utc` in timezone `tz`.
///
/// Days are counted continuously, so "every N days" keeps its rhythm across month ends.
/// An interval above 24 hours that is not a whole number of days runs every 12 hours.
pub fn planning_due(
    now_utc: DateTime<Utc>,
    tz: Tz,
    name: &str,
    plan: &Planning,
    fallback_hours: i32,
) -> bool {
    let local = now_utc.with_timezone(&tz);
    let local_hour = i32::try_from(local.hour()).unwrap_or(0);
    let local_minute = i32::try_from(local.minute()).unwrap_or(0);

    match name {
        "session check" => return local_minute % 5 == 0,
        "daily maintenance" => return local_hour == 3 && local_minute == 45,
        "log retention" => return local_hour == 4 && local_minute == 0,
        _ => {}
    }

    // A full sync covers the recent one; both at once would write the same rows.
    if name == "recent sync" && planning_due(now_utc, tz, "full sync", plan, fallback_hours) {
        return false;
    }

    let (hours, target_hour, target_minute) = match name {
        "recent sync" => (
            plan.config.recent_sync_every_hours,
            plan.sync_hour,
            plan.sync_minute,
        ),
        "full sync" => (
            plan.config.full_sync_every_hours,
            plan.sync_hour,
            plan.sync_minute,
        ),
        "auto backup" => (
            plan.config.backup_every_hours,
            plan.backup_hour,
            plan.backup_minute,
        ),
        "integrity cleanup" => (
            plan.config.integrity_check_every_hours,
            plan.sync_hour,
            plan.sync_minute,
        ),
        _ => (fallback_hours, plan.sync_hour, plan.sync_minute),
    };

    if local_minute != target_minute {
        return false;
    }
    if hours <= 1 {
        return true;
    }
    if hours < 24 {
        return local_hour % hours == 0;
    }
    if hours == 24 {
        return local_hour == target_hour;
    }
    if hours % 24 == 0 {
        let day_step = i64::from(hours / 24);
        return local_hour == target_hour && calendar_day(local.date_naive()) % day_step == 0;
    }
    local_hour % 12 == 0
}

fn calendar_day(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0).map_or(0, |dt| {
        Utc.from_utc_datetime(&dt).timestamp().div_euclid(86_400)
    })
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use jellytrack_db::testdb::TestDatabase;

    use super::{Planning, SchedulerConfig, planning_due, read_planning};

    #[tokio::test]
    async fn saved_planning_changes_schedule_without_restart() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let db = test_db.db();
        let pool = db.as_sqlite().unwrap();

        sqlx::query(
            r#"INSERT INTO "GlobalSettings"("id","resolutionThresholds","syncCronHour","syncCronMinute")
               VALUES('global','{"schedulerIntervals":{"recentSyncEveryHours":6,"fullSyncEveryHours":48,"logRetentionDays":0}}',2,15)"#,
        )
        .execute(pool)
        .await
        .unwrap();

        let first = read_planning(db, &SchedulerConfig::default())
            .await
            .unwrap();
        let at = Utc.with_ymd_and_hms(2026, 10, 9, 6, 15, 0).unwrap();
        assert!(planning_due(at, chrono_tz::UTC, "recent sync", &first, 6));

        sqlx::query(
            r#"UPDATE "GlobalSettings" SET "resolutionThresholds"='{"schedulerIntervals":{"recentSyncEveryHours":12,"logRetentionDays":7}}'"#,
        )
        .execute(pool)
        .await
        .unwrap();

        let next = read_planning(db, &SchedulerConfig::default())
            .await
            .unwrap();
        assert!(!planning_due(at, chrono_tz::UTC, "recent sync", &next, 6));
        assert!(planning_due(
            at + chrono::Duration::hours(6),
            chrono_tz::UTC,
            "recent sync",
            &next,
            6
        ));
        assert_eq!(next.config.log_retention_days, 7);

        let nightly = Utc.with_ymd_and_hms(2026, 10, 9, 3, 45, 0).unwrap();
        assert!(planning_due(
            nightly,
            chrono_tz::UTC,
            "daily maintenance",
            &next,
            24
        ));
        assert!(!planning_due(
            at,
            chrono_tz::UTC,
            "daily maintenance",
            &next,
            24
        ));
    }

    #[tokio::test]
    async fn an_invalid_interval_keeps_its_default_without_stopping_the_scheduler() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let pool = test_db.db().as_sqlite().unwrap();
        sqlx::query(r#"INSERT INTO "GlobalSettings"("id") VALUES('global')"#)
            .execute(pool)
            .await
            .unwrap();
        for (stored, backup_hours) in [
            ("null", 24),
            (r#"{"schedulerIntervals":null}"#, 24),
            (
                r#"{"schedulerIntervals":{"recentSyncEveryHours":null,"backupEveryHours":12}}"#,
                12,
            ),
            (
                r#"{"schedulerIntervals":{"recentSyncEveryHours":99999999999,"backupEveryHours":999}}"#,
                24,
            ),
        ] {
            sqlx::query(r#"UPDATE "GlobalSettings" SET "resolutionThresholds"=?"#)
                .bind(stored)
                .execute(pool)
                .await
                .unwrap();
            let plan = read_planning(test_db.db(), &SchedulerConfig::default())
                .await
                .unwrap();
            assert_eq!(plan.config.recent_sync_every_hours, 6, "{stored}");
            assert_eq!(plan.config.backup_every_hours, backup_hours, "{stored}");
        }
    }

    #[test]
    fn recent_sync_leaves_the_minute_of_a_full_sync() {
        let plan = Planning {
            sync_hour: 6,
            ..Planning::from_config(SchedulerConfig {
                recent_sync_every_hours: 6,
                full_sync_every_hours: 24,
                ..SchedulerConfig::default()
            })
        };
        let due = |hour, name| {
            let at = Utc.with_ymd_and_hms(2026, 10, 9, hour, 0, 0).unwrap();
            planning_due(at, chrono_tz::UTC, name, &plan, 0)
        };
        assert!(due(6, "full sync"));
        assert!(!due(6, "recent sync"));
        assert!(due(12, "recent sync"));
    }

    #[test]
    fn planning_uses_local_tz_and_keeps_multi_day_rhythm() {
        let paris: chrono_tz::Tz = "Europe/Paris".parse().unwrap();
        let p24 = Planning {
            config: SchedulerConfig {
                backup_every_hours: 24,
                ..SchedulerConfig::default()
            },
            sync_hour: 0,
            sync_minute: 0,
            backup_hour: 3,
            backup_minute: 30,
        };
        let winter_utc = Utc.with_ymd_and_hms(2026, 1, 10, 2, 30, 0).unwrap();
        assert!(planning_due(winter_utc, paris, "auto backup", &p24, 24));

        let p48 = Planning {
            config: SchedulerConfig {
                backup_every_hours: 48,
                ..SchedulerConfig::default()
            },
            ..p24
        };
        let mut last: Option<i64> = None;
        for day in 0_i64..70 {
            let local_date = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
                .unwrap()
                .checked_add_days(chrono::Days::new(u64::try_from(day).unwrap()))
                .unwrap();
            let local_dt = paris
                .from_local_datetime(&local_date.and_hms_opt(3, 30, 0).unwrap())
                .single()
                .unwrap();
            if !planning_due(local_dt.with_timezone(&Utc), paris, "auto backup", &p48, 48) {
                continue;
            }
            if let Some(prev) = last {
                assert_eq!(day - prev, 2);
            }
            last = Some(day);
        }
        assert!(last.is_some_and(|d| d >= 60));
    }
}
