//! SQLite/PostgreSQL parity helpers, cumulative completion calculations, and
//! telemetry normalization.
//!
//! Mirrors Go's `internal/stats/parity.go`.

mod completion;

use std::borrow::Cow;
use std::collections::HashMap;

use jellytrack_core::config::DatabaseDriver;

pub(crate) use completion::get_cumulative_completion_with_zapping;
pub use completion::{CompletionEntry, completion_filter_clause, get_cumulative_completion};

/// Increments the counter for `key`, allocating the key only on first sight.
pub(crate) fn bump(counters: &mut HashMap<String, i64>, key: &str) {
    if let Some(count) = counters.get_mut(key) {
        *count += 1;
    } else {
        counters.insert(key.to_owned(), 1);
    }
}

/// Normalizes a media type or library key to its canonical completion rule key
/// without allocating for known media types.
pub(crate) fn library_key_cow(value: &str) -> Cow<'static, str> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("movie")
        || trimmed.eq_ignore_ascii_case("movies")
        || trimmed.eq_ignore_ascii_case("film")
        || trimmed.eq_ignore_ascii_case("films")
    {
        return Cow::Borrowed("movies");
    }
    if trimmed.eq_ignore_ascii_case("series")
        || trimmed.eq_ignore_ascii_case("season")
        || trimmed.eq_ignore_ascii_case("episode")
        || trimmed.eq_ignore_ascii_case("tv")
        || trimmed.eq_ignore_ascii_case("tvshows")
        || trimmed.eq_ignore_ascii_case("shows")
    {
        return Cow::Borrowed("tvshows");
    }
    if trimmed.eq_ignore_ascii_case("audio")
        || trimmed.eq_ignore_ascii_case("track")
        || trimmed.eq_ignore_ascii_case("musicalbum")
        || trimmed.eq_ignore_ascii_case("music")
        || trimmed.eq_ignore_ascii_case("albums")
    {
        return Cow::Borrowed("music");
    }
    if trimmed.eq_ignore_ascii_case("book")
        || trimmed.eq_ignore_ascii_case("audiobook")
        || trimmed.eq_ignore_ascii_case("books")
    {
        return Cow::Borrowed("books");
    }
    Cow::Owned(trimmed.to_ascii_lowercase())
}

/// Normalizes a primary language tag to a 2-letter uppercase ISO-like code
/// (e.g. `"fre"` -> `"FR"`, `"en-US"` -> `"EN"`), returning `""` for unknown or
/// invalid tokens.
pub fn normalize_language_tag(value: &str) -> String {
    let stripped = strip_parenthesized(value);
    let replaced = stripped.replace(['\\', ',', ';'], "/");
    let first_part = replaced.split('/').next().unwrap_or("");
    let normalized = first_part.trim().to_ascii_lowercase().replace('_', "-");
    if invalid_telemetry_token(&normalized) {
        return String::new();
    }
    if let Some(two_letter) = match_two_letter_language(&normalized) {
        return two_letter;
    }
    let Some(first_token) = normalized.split_whitespace().next() else {
        return String::new();
    };
    if invalid_telemetry_token(first_token) {
        return String::new();
    }
    if let Some(code) = quick_language_code(first_token) {
        return code.to_owned();
    }
    let letters: String = first_token
        .chars()
        .filter(char::is_ascii_lowercase)
        .collect();
    if letters.len() >= 2 {
        return letters[..2].to_ascii_uppercase();
    }
    String::new()
}

/// Returns `true` for placeholder or disabled telemetry tokens.
pub fn invalid_telemetry_token(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "none"
            | "off"
            | "disabled"
            | "unknown"
            | "unk"
            | "und"
            | "undefined"
            | "null"
            | "n/a"
            | "na"
            | "-"
    )
}

/// Reports whether `kind` is a visual media type that carries resolution and
/// subtitle telemetry (excludes audio/music/books/unknown).
pub fn visual_telemetry(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "movie" | "episode" | "series" | "season" | "video" | "musicvideo" | "trailer"
    )
}

/// Returns a driver-aware timestamp comparison predicate for mixed SQLite/ISO
/// date strings (`datetime(col) <op> datetime(?)` on SQLite, `col <op> ?` on PostgreSQL).
pub fn date_comparison_clause(driver: DatabaseDriver, column: &str, op: &str) -> String {
    match driver {
        DatabaseDriver::Sqlite => format!("datetime({column}) {op} datetime(?)"),
        DatabaseDriver::Postgres => format!("{column} {op} ?"),
    }
}

/// Returns the portable SQL prefix expression for UTC hour/minute bucketing
/// (`substr(CAST(<column> AS TEXT), 1, <precision>)`).
pub fn heatmap_bucket_expr(column: &str, precision: usize) -> String {
    format!("substr(CAST({column} AS TEXT), 1, {precision})")
}

/// Rounds `val` to `decimals` decimal places using round-half-away-from-zero
/// (matching Go's `math.Round`).
pub fn round_decimals(val: f64, decimals: u32) -> f64 {
    let factor = 10_f64.powi(i32::try_from(decimals).unwrap_or(0));
    (val * factor).round() / factor
}

fn strip_parenthesized(input: &str) -> String {
    input
        .split('\n')
        .map(|line| {
            if let (Some(open), Some(close)) = (line.find('('), line.rfind(')'))
                && close > open
            {
                let mut out = String::with_capacity(line.len() - (close - open + 1));
                out.push_str(&line[..open]);
                out.push_str(&line[close + 1..]);
                out
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn match_two_letter_language(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let is_two_lower = |slice: &[u8]| slice.len() == 2 && slice.iter().all(u8::is_ascii_lowercase);
    if bytes.len() == 2 && is_two_lower(bytes) {
        return Some(value.to_ascii_uppercase());
    }
    if bytes.len() == 5
        && bytes[2] == b'-'
        && is_two_lower(&bytes[..2])
        && is_two_lower(&bytes[3..])
    {
        return Some(value[..2].to_ascii_uppercase());
    }
    None
}

fn quick_language_code(token: &str) -> Option<&'static str> {
    match token {
        "fre" | "fra" | "french" => Some("FR"),
        "eng" | "english" => Some("EN"),
        "spa" | "spanish" => Some("ES"),
        "por" | "portuguese" => Some("PT"),
        "deu" | "ger" | "german" => Some("DE"),
        "ita" | "italian" => Some("IT"),
        "nld" | "dutch" => Some("NL"),
        "zho" | "chi" | "chinese" => Some("ZH"),
        "jpn" | "japanese" => Some("JA"),
        "kor" | "korean" => Some("KO"),
        "rus" | "russian" => Some("RU"),
        "pol" | "polish" => Some("PL"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{StatsError, StatsResult};

    #[test]
    fn resolution_telemetry_excludes_every_non_video_music_type() {
        for kind in [
            "Audio",
            "Track",
            "MusicTrack",
            "MusicAlbum",
            "Music",
            "Song",
            "AudioBook",
            "Book",
            "Unknown",
            "",
        ] {
            assert!(!visual_telemetry(kind), "non-video counted: {kind:?}");
        }
        for kind in ["Movie", "Episode", "Video", "MusicVideo"] {
            assert!(visual_telemetry(kind), "video excluded: {kind:?}");
        }
    }

    #[test]
    fn language_tag_normalization_matches_go() {
        assert_eq!(normalize_language_tag("fre"), "FR");
        assert_eq!(normalize_language_tag("fra (Forced)"), "FR");
        assert_eq!(normalize_language_tag("en_US"), "EN");
        assert_eq!(normalize_language_tag("pt-BR / eng"), "PT");
        assert_eq!(normalize_language_tag("Japanese"), "JA");
        assert_eq!(normalize_language_tag("und"), "");
        assert_eq!(normalize_language_tag("none"), "");
        assert_eq!(normalize_language_tag(""), "");
    }

    #[test]
    fn completion_filter_clause_validates_aliases_and_buckets() -> StatsResult<()> {
        let clause = completion_filter_clause("p", "m", "finished", "", false)?;
        assert!(clause.contains("='completed'"));
        assert!(clause.contains(r#"m."durationMs">0"#));

        let with_zapping = completion_filter_clause("p", "m", "almost", "", true)?;
        assert!(with_zapping.contains("='partial'"));
        assert!(with_zapping.contains(r#"cp."durationWatched" >= 60"#));

        assert!(matches!(
            completion_filter_clause("p; DROP TABLE", "m", "completed", "", false),
            Err(StatsError::InvalidSqlAlias(_))
        ));
        assert!(matches!(
            completion_filter_clause("p", "m", "invalid", "", false),
            Err(StatsError::InvalidCompletionBucket(_))
        ));
        Ok(())
    }

    #[test]
    fn date_comparison_and_heatmap_expr_parity() {
        assert_eq!(
            date_comparison_clause(DatabaseDriver::Sqlite, r#"p."startedAt""#, ">="),
            r#"datetime(p."startedAt") >= datetime(?)"#
        );
        assert_eq!(
            date_comparison_clause(DatabaseDriver::Postgres, r#"p."startedAt""#, ">="),
            r#"p."startedAt" >= ?"#
        );
        assert_eq!(
            heatmap_bucket_expr(r#"p."startedAt""#, 13),
            r#"substr(CAST(p."startedAt" AS TEXT), 1, 13)"#
        );
    }
}
