//! Timestamp parsing and formatting for every form stored in SQLite or printed by PostgreSQL.

use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::{Encode, Postgres, Sqlite, Type};

use crate::error::{DbError, DbResult};

const OFFSET_LAYOUTS: &[&str] = &["%Y-%m-%d %H:%M:%S%.f%#z", "%Y-%m-%dT%H:%M:%S%.f%#z"];

const NAIVE_LAYOUTS: &[&str] = &["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"];

/// Parses every timestamp format stored by any JellyTrack version or emitted by
/// SQLite and PostgreSQL:
/// - RFC 3339 / RFC 3339 Nano (`2026-10-07T10:00:00.123456789Z`, `+02:00`, ...)
/// - PostgreSQL text output (`2026-10-07 10:00:00.123456+00`, `+02:00`, `Z`)
/// - SQLite `CURRENT_TIMESTAMP` (`2026-10-07 10:00:00`) — treated as UTC
/// - ISO-8601 without timezone (`2026-10-07T10:00:00`) — treated as UTC
pub fn parse_time(value: &str) -> DbResult<DateTime<Utc>> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Ok(parsed.with_timezone(&Utc));
    }

    for layout in OFFSET_LAYOUTS {
        if let Ok(parsed) = DateTime::parse_from_str(value, layout) {
            return Ok(parsed.with_timezone(&Utc));
        }
    }

    for layout in NAIVE_LAYOUTS {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, layout) {
            return Ok(parsed.and_utc());
        }
    }

    Err(DbError::InvalidTimestamp(value.to_owned()))
}

/// Formats a UTC timestamp in RFC 3339 form with a `Z` suffix, without the trailing
/// zeros of the fraction: the text already stored by earlier versions.
pub fn format_utc(dt: DateTime<Utc>) -> String {
    let raw = dt.to_rfc3339_opts(SecondsFormat::Nanos, true);
    let Some(without_z) = raw.strip_suffix('Z') else {
        return raw;
    };
    let Some((prefix, frac)) = without_z.split_once('.') else {
        return raw;
    };
    let trimmed = frac.trim_end_matches('0');
    if trimmed.is_empty() {
        format!("{prefix}Z")
    } else {
        format!("{prefix}.{trimmed}Z")
    }
}

/// Rewrites a timestamp read as text into the RFC 3339 form that browsers parse
/// reliably; PostgreSQL and SQLite both print `2026-10-07 10:00:00` with a space.
pub fn api_time(raw: String) -> String {
    match parse_time(&raw) {
        Ok(parsed) => format_utc(parsed),
        Err(_) => raw,
    }
}

/// A date bound to either database: `TIMESTAMPTZ` on PostgreSQL, and on SQLite the text of
/// [`format_utc`], which every stored date uses because dates are compared as text.
#[derive(Debug, Clone, Copy)]
pub struct Timestamp(pub DateTime<Utc>);

impl Type<Sqlite> for Timestamp {
    fn type_info() -> <Sqlite as sqlx::Database>::TypeInfo {
        <String as Type<Sqlite>>::type_info()
    }
}

impl Encode<'_, Sqlite> for Timestamp {
    fn encode_by_ref(
        &self,
        buf: &mut <Sqlite as sqlx::Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        <String as Encode<'_, Sqlite>>::encode(format_utc(self.0), buf)
    }
}

impl Type<Postgres> for Timestamp {
    fn type_info() -> <Postgres as sqlx::Database>::TypeInfo {
        <DateTime<Utc> as Type<Postgres>>::type_info()
    }
}

impl Encode<'_, Postgres> for Timestamp {
    fn encode_by_ref(
        &self,
        buf: &mut <Postgres as sqlx::Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        <DateTime<Utc> as Encode<'_, Postgres>>::encode_by_ref(&self.0, buf)
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn api_time_normalizes_database_text() {
        for raw in [
            "2026-10-07 10:00:00",
            "2026-10-07 12:00:00+02",
            "2026-10-07 10:00:00Z",
            "2026-10-07T10:00:00Z",
        ] {
            assert_eq!(api_time(raw.to_owned()), "2026-10-07T10:00:00Z");
        }
        assert_eq!(api_time("never".to_owned()), "never");
    }

    #[test]
    fn parses_all_supported_database_layouts() {
        let expected_whole = Utc.with_ymd_and_hms(2026, 10, 7, 10, 0, 0).unwrap();
        assert_eq!(parse_time("2026-10-07T10:00:00Z").unwrap(), expected_whole);
        assert_eq!(parse_time("2026-10-07 10:00:00").unwrap(), expected_whole);
        assert_eq!(parse_time("2026-10-07T10:00:00").unwrap(), expected_whole);
        assert_eq!(
            parse_time("2026-10-07 10:00:00+00").unwrap(),
            expected_whole
        );
        assert_eq!(
            parse_time("2026-10-07 12:00:00+02:00").unwrap(),
            expected_whole
        );
        assert_eq!(
            parse_time("2026-10-07 12:00:00+02").unwrap(),
            expected_whole
        );

        let expected_frac = Utc.with_ymd_and_hms(2026, 10, 7, 10, 0, 0).unwrap()
            + chrono::Duration::nanoseconds(123_456_789);
        assert_eq!(
            parse_time("2026-10-07T10:00:00.123456789Z").unwrap(),
            expected_frac
        );
        assert_eq!(
            parse_time("2026-10-07 10:00:00.123456789+00:00").unwrap(),
            expected_frac
        );
        assert_eq!(
            parse_time("2026-10-07 10:00:00.123456789").unwrap(),
            expected_frac
        );
    }

    #[test]
    fn rejects_invalid_timestamps() {
        assert!(matches!(
            parse_time("not-a-timestamp"),
            Err(DbError::InvalidTimestamp(_))
        ));
        assert!(parse_time("").is_err());
    }

    #[test]
    fn format_utc_trims_trailing_zeros() {
        let whole = Utc.with_ymd_and_hms(2026, 10, 7, 10, 0, 0).unwrap();
        assert_eq!(format_utc(whole), "2026-10-07T10:00:00Z");

        let millis = whole + chrono::Duration::milliseconds(250);
        assert_eq!(format_utc(millis), "2026-10-07T10:00:00.25Z");

        let nanos = whole + chrono::Duration::nanoseconds(123_456_789);
        assert_eq!(format_utc(nanos), "2026-10-07T10:00:00.123456789Z");
    }
}
