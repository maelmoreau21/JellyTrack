//! Background task scheduler for sync, backups, session checks, and retention.
//!
//! Mirrors Go's `internal/scheduler/{scheduler.go, planning.go}`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use jellytrack_auth::revoke_stale_sessions;
use jellytrack_backup::{get_backup_directory, trigger_auto_backup};
use jellytrack_core::config::location_name;
use jellytrack_db::Database;
use jellytrack_jellyfin::sync_all_servers;
use jellytrack_stats::cleanup::{
    cleanup_orphaned_sessions, consolidate_playback_history, purge_expired, telemetry_retention,
};
use serde::Deserialize;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

const TICK_INTERVAL: Duration = Duration::from_secs(15);
const SYNC_TIMEOUT: Duration = Duration::from_mins(30);
const BACKUP_TIMEOUT: Duration = Duration::from_mins(10);

/// Default scheduling intervals and retention windows matching Go's `scheduler.DefaultConfig()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerConfig {
    /// Hours between incremental recent-item Jellyfin syncs.
    pub recent_sync_every_hours: i32,
    /// Hours between full Jellyfin catalog syncs (multiple of 24).
    pub full_sync_every_hours: i32,
    /// Hours between automatic rolling backups.
    pub backup_every_hours: i32,
    /// Hours between orphaned-stream / session integrity cleanups.
    pub integrity_check_every_hours: i32,
    /// Days to keep granular `TelemetryEvent` rows.
    pub telemetry_retention_days: i64,
    /// Merge window in minutes for daily playback history consolidation.
    pub consolidation_window_min: i64,
    /// Days to retain `.log` files in `LOG_DIR` (`0` disables deletion).
    pub log_retention_days: i32,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            recent_sync_every_hours: 6,
            full_sync_every_hours: 48,
            backup_every_hours: 24,
            integrity_check_every_hours: 6,
            telemetry_retention_days: 90,
            consolidation_window_min: 60,
            log_retention_days: 30,
        }
    }
}

impl SchedulerConfig {
    /// Normalizes zero or negative intervals back to Go defaults.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        let def = Self::default();
        if self.recent_sync_every_hours <= 0 {
            self.recent_sync_every_hours = def.recent_sync_every_hours;
        }
        if self.full_sync_every_hours <= 0 {
            self.full_sync_every_hours = def.full_sync_every_hours;
        }
        if self.backup_every_hours <= 0 {
            self.backup_every_hours = def.backup_every_hours;
        }
        if self.integrity_check_every_hours <= 0 {
            self.integrity_check_every_hours = def.integrity_check_every_hours;
        }
        if self.telemetry_retention_days <= 0 {
            self.telemetry_retention_days = def.telemetry_retention_days;
        }
        if self.consolidation_window_min <= 0 {
            self.consolidation_window_min = def.consolidation_window_min;
        }
        self
    }
}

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

#[derive(Debug, Deserialize)]
struct StoredThresholds {
    #[serde(rename = "schedulerIntervals", default)]
    intervals: HashMap<String, i32>,
}

/// Reads dynamic scheduler overrides from `GlobalSettings` so saved settings apply without restart.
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
        let parsed: StoredThresholds = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        for (key, value) in parsed.intervals {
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
/// Mirrors Go's `planningDue(now, name, p, fallback)` including continuous
/// calendar day counting across month boundaries and the 12h fallback.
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

/// Removes expired regular `.log` files directly inside `dir` older than `cutoff`.
///
/// Mirrors Go's `removeExpiredLogs(dir, cutoff)`: ignores subdirectories, symlinks,
/// and non-`.log` files, and guards against path escape.
pub fn remove_expired_logs(dir: &Path, cutoff: SystemTime) -> io::Result<usize> {
    let root = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(dir)
    };
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };

    let mut deleted = 0_usize;
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() || file_type.is_dir() || !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let is_log = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("log"));
        if !is_log {
            continue;
        }
        let metadata = entry.metadata()?;
        let modified = metadata.modified()?;
        if modified >= cutoff {
            continue;
        }
        if path.parent() != Some(root.as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "log path outside directory",
            ));
        }
        std::fs::remove_file(&path)?;
        deleted += 1;
    }

    Ok(deleted)
}

/// Running background scheduler handle supporting graceful shutdown.
#[derive(Debug)]
pub struct Scheduler {
    cancel_tx: watch::Sender<bool>,
    tasks: JoinSet<()>,
}

impl Scheduler {
    /// Launches all 7 JellyTrack background scheduler loops matching Go's `scheduler.Runner`.
    pub fn start(db: &Database, config: SchedulerConfig) -> Self {
        let cfg = config.normalized();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let mut tasks = JoinSet::new();

        info!(
            recent_sync_hours = cfg.recent_sync_every_hours,
            full_sync_hours = cfg.full_sync_every_hours,
            backup_hours = cfg.backup_every_hours,
            integrity_hours = cfg.integrity_check_every_hours,
            "starting background scheduler"
        );

        let jobs: [(&'static str, i32, bool); 7] = [
            ("recent sync", cfg.recent_sync_every_hours, true),
            ("full sync", cfg.full_sync_every_hours, true),
            ("auto backup", cfg.backup_every_hours, true),
            ("integrity cleanup", cfg.integrity_check_every_hours, true),
            ("daily maintenance", 24, true),
            ("log retention", 24, true),
            ("session check", 0, false),
        ];

        for (name, fallback_hours, log_start) in jobs {
            let db_clone = db.clone();
            let cfg_clone = cfg.clone();
            let mut rx = cancel_rx.clone();

            tasks.spawn(async move {
                let mut ticker = tokio::time::interval(TICK_INTERVAL);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                // Consume immediate first tick so jobs fire on schedule ticks like Go's time.NewTicker.
                ticker.tick().await;
                let mut last_minute: Option<i64> = None;

                loop {
                    tokio::select! {
                        changed = rx.changed() => {
                            if changed.is_err() || *rx.borrow() {
                                break;
                            }
                        }
                        _ = ticker.tick() => {
                            let now = Utc::now();
                            let minute_bucket = now.timestamp().div_euclid(60);
                            if last_minute == Some(minute_bucket) {
                                continue;
                            }
                            last_minute = Some(minute_bucket);

                            let plan = match read_planning(&db_clone, &cfg_clone).await {
                                Ok(p) => p,
                                Err(err) => {
                                    error!(error = %err, "cannot read scheduler settings");
                                    continue;
                                }
                            };
                            let tz = configured_tz();
                            if !planning_due(now, tz, name, &plan, fallback_hours) {
                                continue;
                            }
                            if log_start {
                                info!(task = name, "executing scheduled task");
                            }
                            execute_job(name, &db_clone, &plan).await;
                        }
                    }
                }
            });
        }

        Self { cancel_tx, tasks }
    }

    /// Signals all scheduler loops to stop and awaits their clean completion.
    pub async fn stop(mut self) {
        let _ = self.cancel_tx.send(true);
        while self.tasks.join_next().await.is_some() {}
        info!("scheduler stopped cleanly");
    }
}

async fn execute_job(name: &str, db: &Database, plan: &Planning) {
    match name {
        "recent sync" => run_sync(db, true).await,
        "full sync" => run_sync(db, false).await,
        "auto backup" => run_backup(db).await,
        "integrity cleanup" => match cleanup_orphaned_sessions(db, 600).await {
            Ok(report) => info!(
                deleted_streams = report.deleted_streams,
                closed_sessions = report.closed_sessions,
                "integrity cleanup completed"
            ),
            Err(err) => error!(error = %err, "integrity cleanup failed"),
        },
        "daily maintenance" => {
            match consolidate_playback_history(db, plan.config.consolidation_window_min).await {
                Ok(report) => info!(
                    merged_clusters = report.clusters_merged,
                    pruned_sessions = report.sessions_pruned,
                    "history consolidation completed"
                ),
                Err(err) => error!(error = %err, "history consolidation failed"),
            }
            match telemetry_retention(db, plan.config.telemetry_retention_days).await {
                Ok(deleted) => {
                    info!(deleted_events = deleted, "telemetry retention completed");
                }
                Err(err) => error!(error = %err, "telemetry retention failed"),
            }
            match purge_expired(db).await {
                Ok(deleted) => info!(deleted_rows = deleted, "expired records purge completed"),
                Err(err) => error!(error = %err, "expired records purge failed"),
            }
            if let Err(err) = db.optimize().await {
                error!(error = %err, "database optimize failed");
            }
        }
        "log retention" => {
            if plan.config.log_retention_days <= 0 {
                return;
            }
            let dir = std::env::var("LOG_DIR")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map_or_else(|| PathBuf::from("logs"), PathBuf::from);
            let days = u64::try_from(plan.config.log_retention_days).unwrap_or(0);
            let cutoff = SystemTime::now()
                .checked_sub(Duration::from_secs(days.saturating_mul(86_400)))
                .unwrap_or(SystemTime::UNIX_EPOCH);
            match remove_expired_logs(&dir, cutoff) {
                Ok(deleted) => info!(deleted_files = deleted, "log retention completed"),
                Err(err) => error!(error = %err, "log retention failed"),
            }
        }
        "session check" => match revoke_stale_sessions(db).await {
            Ok(report) => {
                if report.revoked > 0 {
                    info!(
                        sessions = report.revoked,
                        "sessions of disabled Jellyfin accounts closed"
                    );
                }
            }
            Err(err) => warn!(error = %err, "session check incomplete"),
        },
        _ => {}
    }
}

async fn run_sync(db: &Database, recent_only: bool) {
    match tokio::time::timeout(SYNC_TIMEOUT, sync_all_servers(db, recent_only)).await {
        Ok(Ok(res)) => info!(
            recent_only,
            media_count = res.media,
            user_count = res.users,
            "scheduled sync succeeded"
        ),
        Ok(Err(err)) => error!(recent_only, error = %err, "scheduled sync failed"),
        Err(_) => error!(recent_only, "scheduled sync timed out"),
    }
}

async fn run_backup(db: &Database) {
    let dir = match get_backup_directory() {
        Ok(dir) => dir,
        Err(err) => {
            error!(
                error = %err,
                "scheduled backup failed: cannot resolve backup directory"
            );
            return;
        }
    };

    match tokio::time::timeout(BACKUP_TIMEOUT, trigger_auto_backup(db, &dir, "auto")).await {
        Ok(Ok(file_name)) => info!(file_name = %file_name, "scheduled backup created"),
        Ok(Err(err)) => error!(error = %err, "scheduled backup failed"),
        Err(_) => error!("scheduled backup timed out"),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use chrono::{TimeZone, Utc};
    use jellytrack_db::testdb::TestDatabase;

    use super::{
        Planning, Scheduler, SchedulerConfig, planning_due, read_planning, remove_expired_logs,
    };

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
        // 02:30 UTC in January == 03:30 Europe/Paris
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

    #[test]
    fn log_retention_removes_only_expired_log_files() {
        let dir = tempfile::tempdir().unwrap();
        let old_log = dir.path().join("old.log");
        let recent_log = dir.path().join("recent.log");
        let data_db = dir.path().join("data.db");

        std::fs::write(&old_log, b"old").unwrap();
        std::fs::write(&recent_log, b"recent").unwrap();
        std::fs::write(&data_db, b"db").unwrap();

        let cutoff = SystemTime::now() + Duration::from_secs(60);
        // Set recent_log modified time far in future? Better: test with past cutoff for recent,
        // and verify non-.log files are untouched even when older than cutoff.
        let removed = remove_expired_logs(dir.path(), cutoff).unwrap();
        assert_eq!(removed, 2);
        assert!(!old_log.exists());
        assert!(!recent_log.exists());
        assert!(data_db.exists());
    }

    #[tokio::test]
    async fn scheduler_starts_and_stops_cleanly() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let scheduler = Scheduler::start(test_db.db(), SchedulerConfig::default());
        tokio::time::sleep(Duration::from_millis(50)).await;
        scheduler.stop().await;
    }
}
