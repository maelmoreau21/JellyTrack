//! Excluded-library evaluation, library key/identity normalization, and video resolution helpers.

use std::sync::LazyLock;

use jellytrack_core::identity::normalize_id;
use jellytrack_db::Database;
use regex::Regex;
use serde_json::{Map, Value, json};

use super::upsert::remote_id_lookup;
use crate::payload::{array_value, first_str};

static RESOLUTION_4K: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(4k|2160|3840|ultra[-\s]?hd|uhd)").ok());
static RESOLUTION_1080: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(1080p|1080|full[-\s]?hd|fhd)").ok());
static RESOLUTION_1440: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(1440p|2560x1440|qhd|2k)").ok());
static RESOLUTION_720: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(720p|720|\bhd\b)").ok());
static RESOLUTION_SD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(480p|480|\bsd\b)").ok());

/// Standard HTTP 200 payload returned when an event targets an excluded library.
pub fn ignored_library_response() -> (u16, Value) {
    (
        200,
        json!({
            "success": true,
            "ignored": true,
            "message": "Library excluded.",
        }),
    )
}

/// Reports whether a media item belongs to a library listed in `excluded`, either
/// globally or for this server.
///
/// An entry without a server is a library name, or a category key such as `movies`.
/// Keys are always lowercase: excluding the library "Films" must not drop the
/// playbacks of every other film library.
pub async fn is_library_excluded(
    db: &Database,
    excluded: &[String],
    server_id: &str,
    media_key: &str,
    library: &str,
    collection: &str,
    media_type: &str,
) -> bool {
    if excluded.is_empty() {
        return false;
    }
    let effective_library = if library.is_empty() {
        stored_library_name(db, server_id, media_key)
            .await
            .unwrap_or_default()
    } else {
        library.to_owned()
    };

    let normalized_library = normalize_library_identity(&effective_library);
    let normalized_collection = normalize_library_key(collection);
    let inferred = normalize_library_key(&infer_library(media_type));
    let normalized_type = normalize_library_key(media_type);

    for item in excluded {
        if let Some(rest) = item.strip_prefix("srvlib|") {
            if let Some((scope_server, encoded_name)) = rest.split_once('|')
                && !scope_server.trim().is_empty()
                && !encoded_name.is_empty()
                && let Some(decoded) = query_unescape(encoded_name)
                && scope_server.trim().eq_ignore_ascii_case(server_id)
                && !normalized_library.is_empty()
                && normalize_library_identity(&decoded) == normalized_library
            {
                return true;
            }
            continue;
        }
        if !normalized_library.is_empty() && normalized_library == normalize_library_identity(item)
        {
            return true;
        }
        let key = normalize_library_key(item);
        if !item.contains(char::is_uppercase)
            && !key.is_empty()
            && (key == normalized_collection || key == inferred || key == normalized_type)
        {
            return true;
        }
    }

    false
}

/// Reads the library already stored for a media item when an event does not name it.
async fn stored_library_name(db: &Database, server_id: &str, media_key: &str) -> Option<String> {
    let (expression, value) = remote_id_lookup("jellyfinMediaId", &normalize_id(media_key));
    let sql = db.bind(format!(
        r#"SELECT COALESCE("libraryName",'') FROM "Media" WHERE "serverId"=? AND {expression}=? LIMIT 1"#
    ));
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(&value)
                .fetch_optional(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(&value)
                .fetch_optional(pool)
                .await
        }
    }
    .ok()
    .flatten()
}

/// Decodes URL query-escaped text (`+` -> space, `%XX` -> byte).
fn query_unescape(input: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => {
                bytes.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= raw.len() {
                    return None;
                }
                let hi = hex_digit(raw[i + 1])?;
                let lo = hex_digit(raw[i + 2])?;
                bytes.push((hi << 4) | lo);
                i += 3;
            }
            byte => {
                bytes.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Infers a canonical collection key from a Jellyfin item type.
pub fn infer_library(media_type: &str) -> String {
    let key = normalize_library_key(media_type);
    match key.as_str() {
        "movie" | "film" | "films" | "movies" => "movies".to_owned(),
        "episode" | "season" | "series" | "tv" | "tvshows" | "tvshow" => "tvshows".to_owned(),
        "audio" | "track" | "musicalbum" | "music" => "music".to_owned(),
        "book" | "audiobook" | "comic" | "comicbook" => "books".to_owned(),
        "photo" | "photos" => "photos".to_owned(),
        "video" | "homevideo" | "homevideos" => "homevideos".to_owned(),
        _ => key,
    }
}

/// Normalizes a library display name by lowercasing and collapsing internal whitespace.
pub fn normalize_library_identity(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalizes a video resolution label into canonical buckets (`4K`, `1440p`, `1080p`, `720p`, `SD`, `Unknown`).
pub fn normalize_resolution(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || matches!(
            lower.as_str(),
            "directplay" | "transcode" | "remux" | "unknown"
        )
    {
        return "Unknown".to_owned();
    }
    if RESOLUTION_4K.as_ref().is_some_and(|re| re.is_match(&lower)) {
        return "4K".to_owned();
    }
    if RESOLUTION_1080
        .as_ref()
        .is_some_and(|re| re.is_match(&lower))
    {
        return "1080p".to_owned();
    }
    if RESOLUTION_1440
        .as_ref()
        .is_some_and(|re| re.is_match(&lower))
    {
        return "1440p".to_owned();
    }
    if RESOLUTION_720
        .as_ref()
        .is_some_and(|re| re.is_match(&lower))
    {
        return "720p".to_owned();
    }
    if RESOLUTION_SD.as_ref().is_some_and(|re| re.is_match(&lower)) {
        return "SD".to_owned();
    }
    trimmed.to_owned()
}

/// Normalizes a library or collection key, mapping its aliases to one canonical key.
pub fn normalize_library_key(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter_map(|r| {
            let lower = r.to_ascii_lowercase();
            if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
                Some(lower)
            } else {
                None
            }
        })
        .collect();
    match cleaned.as_str() {
        "movie" | "film" | "films" => "movies".to_owned(),
        "filmsuhd" | "moviesuhd" | "film4k" | "movie4k" => "filmsuhd".to_owned(),
        "tv" | "tvshow" | "tvshows" | "series" | "show" | "shows" | "seriestv" => {
            "tvshows".to_owned()
        }
        "seriesuhd" | "tvshowsuhd" | "series4k" | "tv4k" => "seriesuhd".to_owned(),
        "music" | "musics" | "musique" | "musiques" | "album" | "albums" => "music".to_owned(),
        "book" | "books" | "audiobook" | "audiobooks" | "comic" | "comics" | "comicbook"
        | "comicbooks" => "books".to_owned(),
        "photo" | "photos" => "photos".to_owned(),
        "homevideo" | "homevideos" => "homevideos".to_owned(),
        "livetv" => "livetv".to_owned(),
        _ => cleaned,
    }
}

/// Extracts people names matching `role` (case-insensitive) from `people`/`People`.
pub fn people_names(payload: &Map<String, Value>, role: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in array_value(payload, &["people", "People"]) {
        let Some(person) = raw.as_object() else {
            continue;
        };
        let person_type = first_str(person, &["type", "Type"]);
        if person_type.eq_ignore_ascii_case(role) {
            let name = first_str(person, &["name", "Name"]);
            if !name.is_empty() {
                out.push(name.to_owned());
            }
        }
    }
    out
}

/// Extracts and normalizes media resolution, returning `""` for `"Unknown"` so
/// SQL `COALESCE` preserves previously known resolutions.
pub fn media_resolution(payload: &Map<String, Value>) -> String {
    let value = normalize_resolution(first_str(payload, &["resolution", "Resolution"]));
    if value == "Unknown" {
        String::new()
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_resolutions_and_library_keys() {
        assert_eq!(normalize_resolution("2160p"), "4K");
        assert_eq!(normalize_resolution("Ultra HD"), "4K");
        assert_eq!(normalize_resolution("1080p"), "1080p");
        assert_eq!(normalize_resolution("1440p"), "1440p");
        assert_eq!(normalize_resolution("720p"), "720p");
        assert_eq!(normalize_resolution("SD"), "SD");
        assert_eq!(normalize_resolution("DirectPlay"), "Unknown");
        assert_eq!(normalize_resolution(""), "Unknown");

        assert_eq!(normalize_library_key("Films"), "movies");
        assert_eq!(normalize_library_key("Séries TV"), "sriestv");
        assert_eq!(normalize_library_key("Series TV"), "tvshows");
        assert_eq!(infer_library("Episode"), "tvshows");
        assert_eq!(infer_library("Movie"), "movies");
    }

    #[test]
    fn query_unescape_handles_encoded_and_spaces() {
        assert_eq!(
            query_unescape("My+Library%201").as_deref(),
            Some("My Library 1")
        );
        assert_eq!(query_unescape("S%C3%A9ries").as_deref(), Some("Séries"));
        assert!(query_unescape("%ZZ").is_none());
    }
}
