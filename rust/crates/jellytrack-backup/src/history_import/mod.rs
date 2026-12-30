//! Imports the playback history recorded by another tool before JellyTrack.

mod source;

use std::collections::HashMap;

use chrono::{DateTime, Duration, TimeZone, Utc};
use jellytrack_core::identity::{jellyfin_id_forms, normalize_id};
use jellytrack_db::{
    Database, Timestamp, excluded_libraries_clause, format_utc, on_pool, parse_time,
};
use serde::Serialize;
use uuid::Uuid;

use crate::error::{BackupError, BackupResult};
pub use source::HistorySource;
use source::{SourceHistory, SourcePlay, read_history};

/// What to do with an imported file.
#[derive(Debug, Clone)]
pub struct HistoryImportOptions {
    /// Internal ID of the server the file comes from.
    pub server_id: String,
    /// Also keeps playbacks of titles JellyTrack does not know, under their old name.
    pub keep_missing: bool,
    /// Counts without storing anything.
    pub dry_run: bool,
}

/// Outcome of an import: every row of the file is in exactly one count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryImportReport {
    pub source: HistorySource,
    pub total: usize,
    /// Playbacks added, or that would be with `dry_run`.
    pub imported: usize,
    /// Playbacks already recorded, by JellyTrack or by an earlier import.
    pub duplicates: usize,
    pub unknown_users: usize,
    pub missing_titles: usize,
    /// Titles of libraries excluded in the settings.
    pub excluded: usize,
    pub invalid: usize,
    pub first: Option<String>,
    pub last: Option<String>,
}

struct KnownMedia {
    id: String,
    excluded: bool,
}

struct NewMedia {
    id: String,
    jellyfin_id: String,
    title: String,
    media_type: String,
    parent: Option<String>,
}

struct NewPlay {
    user_id: String,
    media_id: String,
    source_event_id: String,
    play: SourcePlay,
}

type Period = (DateTime<Utc>, DateTime<Utc>);

/// Adds the playbacks of `data` that JellyTrack does not have yet, all or none.
///
/// The file is a Playback Reporting database or TSV backup, or a Jellystat backup. Its
/// dates without an offset are read in `tz`.
pub async fn import_history<Tz>(
    db: &Database,
    data: Vec<u8>,
    tz: Tz,
    options: &HistoryImportOptions,
) -> BackupResult<HistoryImportReport>
where
    Tz: TimeZone + Send + 'static,
{
    let history = read_history(data, tz).await?;
    let users = load_users(db, &options.server_id).await?;
    let known = load_media(db, &options.server_id).await?;
    let periods = load_periods(db, &options.server_id).await?;
    let (report, media, plays) = plan(history, &users, &known, periods, options.keep_missing);
    if !options.dry_run && !plays.is_empty() {
        store(db, &options.server_id, &media, &plays).await?;
    }
    Ok(report)
}

/// Playbacks added by [`import_history`], recognized by their source event.
const IMPORTED: &str = r#""serverId"=? AND "sourceEventId" LIKE 'import:%'"#;

/// Counts the imported playbacks of a server.
pub async fn count_imported_history(db: &Database, server_id: &str) -> BackupResult<i64> {
    let sql = db.bind(format!(
        r#"SELECT CAST(COUNT(*) AS BIGINT) FROM "PlaybackHistory" WHERE {IMPORTED}"#
    ));
    on_pool!(db, pool => {
        sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
            .bind(server_id)
            .fetch_one(pool)
            .await
    })
    .map_err(failed("count imported playbacks"))
}

/// Removes every imported playback of a server, with the titles that only existed for them.
/// Returns how many playbacks were removed.
pub async fn undo_history_import(db: &Database, server_id: &str) -> BackupResult<u64> {
    let plays = db.bind(format!(r#"DELETE FROM "PlaybackHistory" WHERE {IMPORTED}"#));
    // A synchronized title always has a library or a duration.
    let titles = db.bind(
        r#"DELETE FROM "Media" WHERE "serverId"=? AND "isAvailable"=0 AND "libraryName" IS NULL AND "durationMs" IS NULL AND "providerIds"='{}'
           AND NOT EXISTS(SELECT 1 FROM "PlaybackHistory" p WHERE p."mediaId"="Media"."id")
           AND NOT EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."mediaId"="Media"."id")"#,
    );
    let removed: Result<u64, sqlx::Error> = on_pool!(db, pool => {
        async {
            let mut tx = pool.begin().await?;
            let removed = sqlx::query(sqlx::AssertSqlSafe(&*plays))
                .bind(server_id)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            sqlx::query(sqlx::AssertSqlSafe(&*titles))
                .bind(server_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(removed)
        }
        .await
    });
    removed.map_err(failed("undo history import"))
}

fn plan(
    history: SourceHistory,
    users: &HashMap<String, String>,
    known: &HashMap<String, KnownMedia>,
    mut periods: HashMap<(String, String), Vec<Period>>,
    keep_missing: bool,
) -> (HistoryImportReport, Vec<NewMedia>, Vec<NewPlay>) {
    let mut report = HistoryImportReport {
        source: history.source,
        total: history.plays.len() + history.invalid,
        imported: 0,
        duplicates: 0,
        unknown_users: 0,
        missing_titles: 0,
        excluded: 0,
        invalid: history.invalid,
        first: None,
        last: None,
    };
    let mut created: HashMap<String, NewMedia> = HashMap::new();
    let mut plays: Vec<NewPlay> = Vec::new();
    let mut source_plays = history.plays;
    source_plays.sort_by_key(|play| play.started);

    for play in source_plays {
        let user_key = key(&play.user);
        let Some(user_id) = users.get(&user_key) else {
            report.unknown_users += 1;
            continue;
        };
        let item_key = key(&play.item);
        let media_id = match known.get(&item_key) {
            Some(media) if media.excluded => {
                report.excluded += 1;
                continue;
            }
            Some(media) => media.id.clone(),
            None => {
                let missing = missing_media(&play, known).filter(|_| keep_missing);
                let Some(media) = missing else {
                    report.missing_titles += 1;
                    continue;
                };
                created.entry(item_key.clone()).or_insert(media).id.clone()
            }
        };

        let period = (play.started, play.started + Duration::seconds(play.seconds));
        let recorded = periods
            .entry((user_id.clone(), media_id.clone()))
            .or_default();
        if recorded.iter().any(|other| same_view(*other, period)) {
            report.duplicates += 1;
            continue;
        }
        recorded.push(period);
        plays.push(NewPlay {
            user_id: user_id.clone(),
            media_id,
            source_event_id: format!("import:{user_key}:{item_key}:{}", play.started.timestamp()),
            play,
        });
    }

    report.imported = plays.len();
    report.first = plays.first().map(|new| format_utc(new.play.started));
    report.last = plays.last().map(|new| format_utc(new.play.started));
    (report, created.into_values().collect(), plays)
}

/// Two tools that watched the same playback disagree by a few seconds, and a song played
/// in a loop starts as the previous one ends: most of the shorter one must be shared.
fn same_view(a: Period, b: Period) -> bool {
    let shared = a.1.min(b.1) - a.0.max(b.0);
    let shorter = (a.1 - a.0).min(b.1 - b.0);
    shared > Duration::zero() && shared * 2 > shorter
}

/// Describes a title JellyTrack does not have, when the file says enough about it.
fn missing_media(play: &SourcePlay, known: &HashMap<String, KnownMedia>) -> Option<NewMedia> {
    let parent = play
        .parent
        .as_ref()
        .filter(|id| known.contains_key(&key(id)));
    Some(NewMedia {
        id: Uuid::new_v4().to_string(),
        jellyfin_id: normalize_id(&play.item),
        title: play.title.clone()?,
        media_type: play.item_type.clone()?,
        parent: parent.map(|id| normalize_id(id)),
    })
}

/// Comparison key shared by every spelling of an identifier.
fn key(id: &str) -> String {
    jellyfin_id_forms(id.trim()).swap_remove(0)
}

fn failed(context: &'static str) -> impl Fn(sqlx::Error) -> BackupError {
    move |err| BackupError::sqlx(context, err)
}

/// Runs one read that takes the server as its only parameter.
macro_rules! rows_of_server {
    ($db:expr, $sql:expr, $server_id:expr, $context:expr) => {{
        let sql = $db.bind($sql);
        let query = sqlx::AssertSqlSafe(&*sql);
        on_pool!($db, pool => sqlx::query_as(query).bind($server_id).fetch_all(pool).await)
        .map_err(failed($context))
    }};
}

async fn load_users(db: &Database, server_id: &str) -> BackupResult<HashMap<String, String>> {
    let rows: Vec<(String, String)> = rows_of_server!(
        db,
        r#"SELECT "jellyfinUserId","id" FROM "User" WHERE "serverId"=?"#,
        server_id,
        "read accounts"
    )?;
    Ok(rows
        .into_iter()
        .map(|(remote, id)| (key(&remote), id))
        .collect())
}

async fn load_media(db: &Database, server_id: &str) -> BackupResult<HashMap<String, KnownMedia>> {
    let visible = excluded_libraries_clause(db.driver(), "");
    let rows: Vec<(String, String, i64)> = rows_of_server!(
        db,
        format!(
            r#"SELECT "jellyfinMediaId","id",CAST(CASE WHEN {visible} THEN 0 ELSE 1 END AS BIGINT) FROM "Media" WHERE "serverId"=?"#
        ),
        server_id,
        "read titles"
    )?;
    Ok(rows
        .into_iter()
        .map(|(remote, id, excluded)| {
            let excluded = excluded != 0;
            (key(&remote), KnownMedia { id, excluded })
        })
        .collect())
}

async fn load_periods(
    db: &Database,
    server_id: &str,
) -> BackupResult<HashMap<(String, String), Vec<Period>>> {
    let rows: Vec<(String, String, String, Option<String>, i64)> = rows_of_server!(
        db,
        r#"SELECT "userId","mediaId",CAST("startedAt" AS TEXT),CAST("endedAt" AS TEXT),CAST("durationWatched" AS BIGINT) FROM "PlaybackHistory" WHERE "serverId"=? AND "userId" IS NOT NULL AND "eventSource"<>'download'"#,
        server_id,
        "read recorded playbacks"
    )?;
    let mut periods: HashMap<(String, String), Vec<Period>> = HashMap::new();
    for (user, media, started, ended, seconds) in rows {
        let Ok(start) = parse_time(&started) else {
            continue;
        };
        let end = ended
            .and_then(|ended| parse_time(&ended).ok())
            .unwrap_or_else(|| start + Duration::seconds(seconds));
        periods.entry((user, media)).or_default().push((start, end));
    }
    Ok(periods)
}

async fn store(
    db: &Database,
    server_id: &str,
    media: &[NewMedia],
    plays: &[NewPlay],
) -> BackupResult<()> {
    // Not available: the title is known only through its history.
    let media_sql = db.bind(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","parentId","isAvailable") VALUES (?,?,?,?,?,?,0)"#,
    );
    let play_sql = db.bind(
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","durationWatched","startedAt","endedAt") VALUES (?,?,?,?,?,'playback',?,?,?,?,?,?) ON CONFLICT("serverId","sourceEventId") DO NOTHING"#,
    );
    on_pool!(db, pool => {
        let mut tx = pool.begin().await.map_err(failed("begin history import"))?;
        for title in media {
            sqlx::query(sqlx::AssertSqlSafe(&*media_sql))
                .bind(&title.id)
                .bind(server_id)
                .bind(&title.jellyfin_id)
                .bind(&title.title)
                .bind(&title.media_type)
                .bind(&title.parent)
                .execute(&mut *tx)
                .await
                .map_err(failed("import title"))?;
        }
        for new in plays {
            let play = &new.play;
            sqlx::query(sqlx::AssertSqlSafe(&*play_sql))
                .bind(Uuid::new_v4().to_string())
                .bind(server_id)
                .bind(&new.user_id)
                .bind(&new.media_id)
                .bind(play.method)
                .bind(&new.source_event_id)
                .bind(&play.client)
                .bind(&play.device)
                .bind(play.seconds)
                .bind(Timestamp(play.started))
                .bind(Timestamp(play.started + Duration::seconds(play.seconds)))
                .execute(&mut *tx)
                .await
                .map_err(failed("import playback"))?;
        }
        tx.commit().await.map_err(failed("commit history import"))
    })
}
