//! Background task scheduler for sync, backups, session checks, and retention.
//!
//! Planning rules are in [`planning`] and log-file retention in [`retention`].

pub mod planning;
pub mod retention;

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use chrono::Utc;
use jellytrack_auth::revoke_stale_sessions;
use jellytrack_backup::{get_backup_directory, trigger_auto_backup};
use jellytrack_db::Database;
use jellytrack_jellyfin::sync_all_servers;
use jellytrack_stats::cleanup::{
    cleanup_orphaned_sessions, consolidate_playback_history, purge_expired, telemetry_retention,
};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

pub use planning::{Planning, configured_tz, planning_due, read_planning};
pub use retention::remove_expired_logs;

const TICK_INTERVAL: Duration = Duration::from_secs(15);
const SYNC_TIMEOUT: Duration = Duration::from_mins(30);
const BACKUP_TIMEOUT: Duration = Duration::from_mins(10);

/// Scheduling intervals and retention windows.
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
    /// Replaces zero or negative intervals with their default.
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

/// Running background scheduler handle supporting graceful shutdown.
#[derive(Debug)]
pub struct Scheduler {
    cancel_tx: watch::Sender<bool>,
    tasks: JoinSet<()>,
}

impl Scheduler {
    /// Launches one loop per background job, so that a long one never delays the others.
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
                            if !run_until_stopped(&mut rx, execute_job(name, &db_clone, &plan)).await {
                                break;
                            }
                        }
                    }
                }
            });
        }

        Self { cancel_tx, tasks }
    }

    /// Tells every loop to stop, interrupting its running job, without waiting.
    pub fn request_stop(&self) {
        let _ = self.cancel_tx.send(true);
    }

    /// Signals all scheduler loops to stop and awaits their clean completion.
    pub async fn stop(mut self) {
        self.request_stop();
        while self.tasks.join_next().await.is_some() {}
        info!("scheduler stopped cleanly");
    }
}

/// Runs `job` to completion, or drops it as soon as shutdown is requested: a sync may
/// last 30 minutes, far beyond a container's stop grace period. Open transactions roll
/// back. Returns `false` when the scheduler must stop.
async fn run_until_stopped(rx: &mut watch::Receiver<bool>, job: impl Future<Output = ()>) -> bool {
    tokio::select! {
        () = job => true,
        _ = rx.wait_for(|stop| *stop) => false,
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
        "daily maintenance" => run_daily_maintenance(db, plan).await,
        "log retention" => run_log_retention(plan),
        "session check" => match revoke_stale_sessions(db).await {
            Ok(report) => {
                if report.revoked > 0 {
                    info!(
                        sessions = report.revoked,
                        "sessions of disabled Jellyfin accounts closed"
                    );
                }
                if !report.errors.is_empty() {
                    warn!(errors = ?report.errors, "session check incomplete");
                }
            }
            Err(err) => warn!(error = %err, "session check incomplete"),
        },
        _ => {}
    }
}

async fn run_daily_maintenance(db: &Database, plan: &Planning) {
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

fn run_log_retention(plan: &Planning) {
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
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use jellytrack_db::testdb::TestDatabase;

    use super::{Planning, Scheduler, SchedulerConfig, execute_job, run_until_stopped};

    #[tokio::test]
    async fn scheduler_starts_and_stops_cleanly() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let scheduler = Scheduler::start(test_db.db(), SchedulerConfig::default());
        tokio::time::sleep(Duration::from_millis(50)).await;
        scheduler.stop().await;
    }

    #[tokio::test]
    async fn requesting_a_stop_ends_every_loop() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let mut scheduler = Scheduler::start(test_db.db(), SchedulerConfig::default());
        scheduler.request_stop();
        let ended = async { while scheduler.tasks.join_next().await.is_some() {} };
        tokio::time::timeout(Duration::from_secs(5), ended)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn stop_interrupts_a_running_job() {
        let (stop, mut stopped) = tokio::sync::watch::channel(false);
        assert!(run_until_stopped(&mut stopped, std::future::ready(())).await);

        let job =
            tokio::spawn(
                async move { run_until_stopped(&mut stopped, std::future::pending()).await },
            );
        tokio::task::yield_now().await;
        stop.send(true).unwrap();
        let finished = tokio::time::timeout(Duration::from_secs(5), job).await;
        assert!(!finished.unwrap().unwrap());
    }

    #[derive(Clone, Default)]
    struct LogBuffer(Arc<Mutex<Vec<u8>>>);

    impl io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn session_check_reports_unreadable_servers() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        sqlx::query(
            r#"INSERT INTO "AuthSession"("id","username","role","expiresAt","identity") VALUES('s','alice','user','2999-01-01T00:00:00Z','{"authServerId":"gone","jellyfinUserId":"u"}')"#,
        )
        .execute(test_db.as_sqlite().unwrap())
        .await
        .unwrap();

        let logs = LogBuffer::default();
        let writer = logs.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        let plan = Planning::from_config(SchedulerConfig::default());
        execute_job("session check", test_db.db(), &plan).await;
        drop(guard);

        let output = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        assert!(output.contains("session check incomplete"), "{output}");
        assert!(output.contains("server gone"), "{output}");
    }
}
