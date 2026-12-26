//! SQL execution and row scanning for playback history pages and totals.

use jellytrack_db::{Database, api_time};
use jellytrack_stats::{SqlParam, bind_postgres_query, bind_sqlite_query};
use serde_json::{Map, Value, json};
use sqlx::Row;

pub(super) async fn query_hist_count(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> Result<i64, sqlx::Error> {
    let query = sqlx::AssertSqlSafe(sql);
    match db {
        Database::Sqlite(pool) => bind_sqlite_query(sqlx::query(query), params)
            .fetch_one(pool)
            .await?
            .try_get(0),
        Database::Postgres(pool) => bind_postgres_query(sqlx::query(query), params)
            .fetch_one(pool)
            .await?
            .try_get(0),
    }
}

pub(super) async fn fetch_history_page(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> Result<Vec<Map<String, Value>>, sqlx::Error> {
    let query = sqlx::AssertSqlSafe(sql);
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(query), params)
                .fetch_all(pool)
                .await?;
            rows.iter().map(scan_history_row_sqlite).collect()
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(query), params)
                .fetch_all(pool)
                .await?;
            rows.iter().map(scan_history_row_postgres).collect()
        }
    }
}

struct RawHistoryItem {
    id: String,
    started: String,
    ended: Option<String>,
    duration: i64,
    method: String,
    user: Option<String>,
    title: String,
    kind: String,
    library: Option<String>,
    mid: String,
    uid: String,
    jid: Option<String>,
    sid: String,
    client: Option<String>,
    device: Option<String>,
    ip: Option<String>,
    country: Option<String>,
    city: Option<String>,
    acodec: Option<String>,
    alang: Option<String>,
    scodec: Option<String>,
    slang: Option<String>,
    bitrate: Option<i64>,
    pauses: i32,
    audio_changes: i32,
    subtitle_changes: i32,
    seeks: i32,
    rewatches: i32,
    speed_changes: i32,
    source: String,
    resolution: Option<String>,
    media_duration: i64,
    parent: Option<String>,
    artist: Option<String>,
    active: bool,
}

fn raw_history_to_map(item: RawHistoryItem) -> Map<String, Value> {
    let bitrate_val = match item.bitrate {
        Some(b) if b > 0 => {
            #[allow(clippy::cast_precision_loss)]
            let mut v = b as f64;
            if v >= 10_000.0 {
                v /= 1000.0;
            }
            json!(v)
        }
        _ => Value::Null,
    };

    let opt_str = |v: Option<String>| v.map_or(Value::Null, Value::String);

    let mut map = Map::with_capacity(40);
    map.insert("id".to_owned(), Value::String(item.id));
    map.insert("mediaId".to_owned(), Value::String(item.mid));
    map.insert("userId".to_owned(), Value::String(item.uid));
    map.insert("serverId".to_owned(), Value::String(item.sid));
    map.insert("jellyfinMediaId".to_owned(), opt_str(item.jid));
    map.insert(
        "startedAt".to_owned(),
        Value::String(api_time(item.started)),
    );
    map.insert("endedAt".to_owned(), opt_str(item.ended.map(api_time)));
    map.insert(
        "durationMs".to_owned(),
        Value::Number((item.duration * 1000).into()),
    );
    map.insert(
        "durationWatched".to_owned(),
        Value::Number(item.duration.into()),
    );
    map.insert(
        "mediaDurationMs".to_owned(),
        Value::Number(item.media_duration.into()),
    );
    map.insert("playMethod".to_owned(), Value::String(item.method));
    map.insert("username".to_owned(), opt_str(item.user));
    map.insert("title".to_owned(), Value::String(item.title));
    map.insert("type".to_owned(), Value::String(item.kind));
    map.insert("library".to_owned(), opt_str(item.library));
    map.insert("clientName".to_owned(), opt_str(item.client));
    map.insert("deviceName".to_owned(), opt_str(item.device));
    map.insert("ipAddress".to_owned(), opt_str(item.ip));
    map.insert("country".to_owned(), opt_str(item.country));
    map.insert("city".to_owned(), opt_str(item.city));
    map.insert("audioCodec".to_owned(), opt_str(item.acodec));
    map.insert("audioLanguage".to_owned(), opt_str(item.alang));
    map.insert("subtitleCodec".to_owned(), opt_str(item.scodec));
    map.insert("subtitleLanguage".to_owned(), opt_str(item.slang));
    map.insert("bitrate".to_owned(), bitrate_val);
    map.insert("pauseCount".to_owned(), Value::Number(item.pauses.into()));
    map.insert(
        "audioChanges".to_owned(),
        Value::Number(item.audio_changes.into()),
    );
    map.insert(
        "subtitleChanges".to_owned(),
        Value::Number(item.subtitle_changes.into()),
    );
    map.insert("seekCount".to_owned(), Value::Number(item.seeks.into()));
    map.insert(
        "rewatchCount".to_owned(),
        Value::Number(item.rewatches.into()),
    );
    map.insert(
        "speedChangeCount".to_owned(),
        Value::Number(item.speed_changes.into()),
    );
    map.insert("eventSource".to_owned(), Value::String(item.source));
    map.insert("resolution".to_owned(), opt_str(item.resolution));
    map.insert("parentId".to_owned(), opt_str(item.parent));
    map.insert("artist".to_owned(), opt_str(item.artist));
    map.insert("isActuallyActive".to_owned(), Value::Bool(item.active));
    map
}

macro_rules! impl_history_scanner {
    ($fn_name:ident, $row_ty:ty) => {
        fn $fn_name(r: &$row_ty) -> Result<Map<String, Value>, sqlx::Error> {
            Ok(raw_history_to_map(RawHistoryItem {
                id: r.try_get(0)?,
                started: r.try_get(1)?,
                ended: r.try_get(2)?,
                duration: r.try_get(3)?,
                method: r.try_get(4)?,
                user: r.try_get(5)?,
                title: r.try_get(6)?,
                kind: r.try_get(7)?,
                library: r.try_get(8)?,
                mid: r.try_get(9)?,
                uid: r.try_get(10)?,
                jid: r.try_get(11)?,
                sid: r.try_get(12)?,
                client: r.try_get(13)?,
                device: r.try_get(14)?,
                ip: r.try_get(15)?,
                country: r.try_get(16)?,
                city: r.try_get(17)?,
                acodec: r.try_get(18)?,
                alang: r.try_get(19)?,
                scodec: r.try_get(20)?,
                slang: r.try_get(21)?,
                bitrate: r.try_get(22)?,
                pauses: r.try_get(23)?,
                audio_changes: r.try_get(24)?,
                subtitle_changes: r.try_get(25)?,
                seeks: r.try_get(26)?,
                rewatches: r.try_get(27)?,
                speed_changes: r.try_get(28)?,
                source: r.try_get(29)?,
                resolution: r.try_get(30)?,
                media_duration: r.try_get(31)?,
                parent: r.try_get(32)?,
                artist: r.try_get(33)?,
                active: r.try_get(34)?,
            }))
        }
    };
}

impl_history_scanner!(scan_history_row_sqlite, sqlx::sqlite::SqliteRow);
impl_history_scanner!(scan_history_row_postgres, sqlx::postgres::PgRow);
