//! Dynamic cross-driver SQL row scanning and media normalization helpers.
//!
//! Mirrors Go's `Handler.recoveredRows`, `mediaNumber`, `mediaString`,
//! `mediaQuality`, and `historicalLibraryKey`.

use std::convert::identity;

use chrono::{DateTime, NaiveDateTime, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, bind_query, format_utc};
use serde_json::{Map, Number, Value};
use sqlx::postgres::PgRow;
use sqlx::sqlite::SqliteRow;
use sqlx::{Column as _, Row as _, TypeInfo as _, ValueRef as _};
use unicode_normalization::UnicodeNormalization as _;

use crate::responses::parse_string_list;

/// Typed parameter value for dynamic SQLite / PostgreSQL queries.
#[derive(Debug, Clone)]
pub enum SqlArg {
    /// UTF-8 string parameter.
    Text(String),
    /// 64-bit signed integer parameter.
    Int(i64),
    /// 64-bit floating-point parameter.
    Float(f64),
    /// Timestamp parameter (RFC 3339 text on SQLite, `TIMESTAMPTZ` on PostgreSQL).
    Time(DateTime<Utc>),
}

impl From<String> for SqlArg {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&str> for SqlArg {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<i64> for SqlArg {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for SqlArg {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

/// Binds every [`SqlArg`] of a dynamic query for the given driver.
macro_rules! bind_args {
    ($query:expr, $args:expr, $time:expr) => {{
        let mut query = $query;
        for arg in $args {
            query = match arg {
                SqlArg::Text(s) => query.bind(s),
                SqlArg::Int(i) => query.bind(*i),
                SqlArg::Float(f) => query.bind(*f),
                SqlArg::Time(at) => query.bind($time(*at)),
            };
        }
        query
    }};
}

/// Executes a dynamic SQL query across SQLite or PostgreSQL and converts each row
/// into a JSON object map matching Go's `recoveredRows` contract.
pub async fn query_json_rows(
    db: &Database,
    raw_sql: &str,
    args: &[SqlArg],
) -> Result<Vec<Map<String, Value>>, sqlx::Error> {
    let bound = bind_query(raw_sql, db.driver());
    match db {
        Database::Sqlite(pool) => {
            let q = sqlx::query(sqlx::AssertSqlSafe(&*bound));
            let rows = bind_args!(q, args, format_utc).fetch_all(pool).await?;
            Ok(rows.iter().map(decode_sqlite_row).collect())
        }
        Database::Postgres(pool) => {
            let q = sqlx::query(sqlx::AssertSqlSafe(&*bound));
            let rows = bind_args!(q, args, identity).fetch_all(pool).await?;
            Ok(rows.iter().map(decode_pg_row).collect())
        }
    }
}

/// Executes a query returning a single `i64` scalar across SQLite or PostgreSQL.
pub async fn query_scalar_i64(
    db: &Database,
    raw_sql: &str,
    args: &[SqlArg],
) -> Result<i64, sqlx::Error> {
    let bound = bind_query(raw_sql, db.driver());
    match db {
        Database::Sqlite(pool) => {
            let q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*bound));
            bind_args!(q, args, format_utc).fetch_one(pool).await
        }
        Database::Postgres(pool) => {
            let q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*bound));
            bind_args!(q, args, identity).fetch_one(pool).await
        }
    }
}

fn decode_sqlite_row(row: &SqliteRow) -> Map<String, Value> {
    let mut entry = Map::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let name = col.name();
        let raw = decode_sqlite_cell(row, idx, col.type_info().name());
        let normalized = normalize_column_value(name, raw, DatabaseDriver::Sqlite);
        entry.insert(name.to_owned(), normalized);
    }
    add_media_aliases(&mut entry);
    entry
}

fn decode_sqlite_cell(row: &SqliteRow, idx: usize, type_name: &str) -> Value {
    if let Ok(raw) = row.try_get_raw(idx)
        && raw.is_null()
    {
        return Value::Null;
    }
    match type_name {
        "BOOLEAN" => row
            .try_get::<bool, _>(idx)
            .map(Value::Bool)
            .or_else(|_| row.try_get::<i64, _>(idx).map(|n| Value::Bool(n != 0)))
            .unwrap_or(Value::Null),
        "INTEGER" | "INT" | "BIGINT" => row
            .try_get::<i64, _>(idx)
            .map(|n| Value::Number(n.into()))
            .or_else(|_| row.try_get::<f64, _>(idx).map(float_to_value))
            .or_else(|_| row.try_get::<String, _>(idx).map(Value::String))
            .unwrap_or(Value::Null),
        "REAL" | "FLOAT" | "DOUBLE" => row
            .try_get::<f64, _>(idx)
            .map(float_to_value)
            .or_else(|_| row.try_get::<i64, _>(idx).map(|n| Value::Number(n.into())))
            .unwrap_or(Value::Null),
        _ => {
            if let Ok(s) = row.try_get::<String, _>(idx) {
                Value::String(s)
            } else if let Ok(n) = row.try_get::<i64, _>(idx) {
                Value::Number(n.into())
            } else if let Ok(f) = row.try_get::<f64, _>(idx) {
                float_to_value(f)
            } else if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                Value::String(String::from_utf8_lossy(&bytes).into_owned())
            } else {
                Value::Null
            }
        }
    }
}

fn decode_pg_row(row: &PgRow) -> Map<String, Value> {
    let mut entry = Map::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let name = col.name();
        let raw = decode_pg_cell(row, idx, col.type_info().name());
        let normalized = normalize_column_value(name, raw, DatabaseDriver::Postgres);
        entry.insert(name.to_owned(), normalized);
    }
    add_media_aliases(&mut entry);
    entry
}

fn decode_pg_cell(row: &PgRow, idx: usize, type_name: &str) -> Value {
    if let Ok(raw) = row.try_get_raw(idx)
        && raw.is_null()
    {
        return Value::Null;
    }
    match type_name {
        "BOOL" => row.try_get::<bool, _>(idx).map_or(Value::Null, Value::Bool),
        "INT2" => row
            .try_get::<i16, _>(idx)
            .map_or(Value::Null, |n| Value::Number(i64::from(n).into())),
        "INT4" => row
            .try_get::<i32, _>(idx)
            .map_or(Value::Null, |n| Value::Number(i64::from(n).into())),
        "INT8" => row
            .try_get::<i64, _>(idx)
            .map_or(Value::Null, |n| Value::Number(n.into())),
        "FLOAT4" => row
            .try_get::<f32, _>(idx)
            .map_or(Value::Null, |f| float_to_value(f64::from(f))),
        "FLOAT8" => row
            .try_get::<f64, _>(idx)
            .map_or(Value::Null, float_to_value),
        "TEXT[]" | "_TEXT" | "VARCHAR[]" | "_VARCHAR" => row
            .try_get::<Vec<String>, _>(idx)
            .map_or(Value::Null, |list| {
                Value::Array(list.into_iter().map(Value::String).collect())
            }),
        "TIMESTAMPTZ" => row
            .try_get::<DateTime<Utc>, _>(idx)
            .map_or(Value::Null, |dt| Value::String(format_utc(dt))),
        "TIMESTAMP" => row
            .try_get::<NaiveDateTime, _>(idx)
            .map_or(Value::Null, |dt| Value::String(format_utc(dt.and_utc()))),
        "JSON" | "JSONB" => row
            .try_get::<Value, _>(idx)
            .map(|v| Value::String(v.to_string()))
            .or_else(|_| row.try_get::<String, _>(idx).map(Value::String))
            .unwrap_or(Value::Null),
        "NUMERIC" => row
            .try_get_raw(idx)
            .ok()
            .and_then(|raw| decode_pg_numeric(raw.as_bytes().ok()?))
            .unwrap_or(Value::Null),
        _ => {
            if let Ok(s) = row.try_get::<String, _>(idx) {
                Value::String(s)
            } else if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                Value::String(String::from_utf8_lossy(&bytes).into_owned())
            } else {
                Value::Null
            }
        }
    }
}

/// Decodes PostgreSQL's binary `NUMERIC`, the type of `SUM(bigint)` and of decimal
/// divisions: digit count, weight, sign and scale, then base-10000 digits.
///
/// Whole values stay integers so that callers can read them with `as_i64`.
fn decode_pg_numeric(bytes: &[u8]) -> Option<Value> {
    const NEGATIVE: u16 = 0x4000;
    let mut words = bytes
        .as_chunks()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair));
    let count = i32::from(words.next()?);
    let weight = i32::from(words.next()?.cast_signed());
    let sign = words.next()?;
    let _scale = words.next()?;
    if sign != 0 && sign != NEGATIVE {
        return None; // NaN or infinity
    }

    let exponent = weight + 1 - count;
    let digits: Vec<u16> = words.collect();
    let whole = u32::try_from(exponent).ok().and_then(|power| {
        digits
            .iter()
            .try_fold(0_i64, |acc, &digit| {
                acc.checked_mul(10_000)?.checked_add(i64::from(digit))
            })?
            .checked_mul(10_000_i64.checked_pow(power)?)
    });
    if let Some(whole) = whole {
        return Some(Value::from(if sign == NEGATIVE { -whole } else { whole }));
    }

    let mantissa = digits
        .iter()
        .fold(0.0_f64, |acc, &digit| acc * 10_000.0 + f64::from(digit));
    // Dividing by an exact power of ten rounds once; multiplying by 1e-4 rounds twice.
    let value = if exponent < 0 {
        mantissa / 10_000_f64.powi(-exponent)
    } else {
        mantissa * 10_000_f64.powi(exponent)
    };
    Some(float_to_value(if sign == NEGATIVE {
        -value
    } else {
        value
    }))
}

fn normalize_column_value(name: &str, value: Value, driver: DatabaseDriver) -> Value {
    if matches!(name, "genres" | "directors" | "actors" | "studios") {
        return match value {
            Value::Array(_) => value,
            Value::String(text) => {
                let items = if driver == DatabaseDriver::Postgres && text.starts_with('{') {
                    parse_pg_text_array(&text)
                } else {
                    parse_string_list(&text)
                };
                Value::Array(items.into_iter().map(Value::String).collect())
            }
            _ => Value::Array(Vec::new()),
        };
    }
    if name == "isActive"
        && let Some(n) = value.as_i64()
    {
        return Value::Bool(n != 0);
    }
    value
}

fn add_media_aliases(entry: &mut Map<String, Value>) {
    if let Some(lib) = entry.get("libraryName").cloned() {
        entry.insert("library".to_owned(), lib);
    }
    if let Some(size) = entry.get("size").cloned() {
        entry.insert("sizeBytes".to_owned(), size);
    }
}

fn parse_pg_text_array(raw: &str) -> Vec<String> {
    let trimmed = raw
        .trim()
        .strip_prefix('{')
        .unwrap_or(raw)
        .strip_suffix('}')
        .unwrap_or(raw);
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && ch == ',' {
            out.push(std::mem::take(&mut current));
            continue;
        }
        current.push(ch);
    }
    out.push(current);
    out
}

/// Converts a finite `f64` into a JSON number (or `Value::Null` if non-finite).
pub fn float_to_value(f: f64) -> Value {
    Number::from_f64(f).map_or(Value::Null, Value::Number)
}

/// Extracts a numeric `f64` value from any JSON value (number or numeric string).
pub fn media_number(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Extracts a string slice from a JSON value, or `""` when absent/non-string.
pub fn media_string(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

/// Extracts a string vector from a JSON array value.
pub fn media_string_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Classifies a resolution string into canonical display buckets (`4K`, `1440p`, `1080p`, `720p`, `SD`).
pub fn media_quality(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("4k") || lower.contains("2160") {
        "4K"
    } else if lower.contains("1440") {
        "1440p"
    } else if lower.contains("1080") {
        "1080p"
    } else if lower.contains("720") {
        "720p"
    } else if !lower.is_empty() && lower != "unknown" {
        "SD"
    } else {
        ""
    }
}

/// Normalizes a library display name into a historical grouping key matching Go's `historicalLibraryKey`.
pub fn historical_library_key(value: &str) -> String {
    let normalized: String = value
        .trim()
        .to_lowercase()
        .nfd()
        .filter(|&ch| {
            let cp = u32::from(ch);
            !((0x0300..=0x036F).contains(&cp) || ch.is_whitespace() || ch == '_' || ch == '-')
        })
        .collect();

    match normalized.as_str() {
        "movie" | "movies" | "film" | "films" => "movies".to_owned(),
        "filmsuhd" | "moviesuhd" | "film4k" | "films4k" | "movie4k" | "movies4k" => {
            "filmsuhd".to_owned()
        }
        "tv" | "tvshow" | "tvshows" | "series" | "show" | "shows" | "seriestv" => {
            "tvshows".to_owned()
        }
        "seriesuhd" | "tvshowsuhd" | "series4k" | "tv4k" => "seriesuhd".to_owned(),
        "music" | "musics" | "musique" | "musiques" | "album" | "albums" => "music".to_owned(),
        "book" | "books" | "livre" | "livres" | "audiobook" | "audiobooks" | "comic" | "comics"
        | "comicbook" | "comicbooks" => "books".to_owned(),
        "photo" | "photos" => "photos".to_owned(),
        "homevideo" | "homevideos" => "homevideos".to_owned(),
        "livetv" => "livetv".to_owned(),
        _ => normalized,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::decode_pg_numeric;

    #[test]
    fn decodes_postgres_binary_numeric() {
        let decode = |words: &[u16]| {
            let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
            decode_pg_numeric(&bytes)
        };
        assert_eq!(decode(&[0, 0, 0, 0]), Some(json!(0)));
        // 4200000, stored without its trailing zero digit group
        assert_eq!(decode(&[1, 1, 0, 0, 420]), Some(json!(4_200_000)));
        assert_eq!(decode(&[2, 1, 0x4000, 0, 1, 5]), Some(json!(-10_005)));
        assert_eq!(decode(&[2, 0, 0, 4, 66, 6667]), Some(json!(66.6667)));
        assert_eq!(decode(&[1, 0xFFFF, 0, 2, 2500]), Some(json!(0.25)));
        assert_eq!(decode(&[0, 0, 0xC000, 0]), None); // NaN
    }
}
