//! Media catalog SQL helpers and response DTOs.
//!
//! Mirrors Go's `internal/media` (`media.go`, `library_name.go`, `parent_match.go`).

use jellytrack_core::config::DatabaseDriver;
use serde::{Deserialize, Serialize};

/// Returns the SQL predicate filtering out media whose `"libraryName"` appears in
/// `GlobalSettings."excludedLibraries"`.
///
/// `alias` must be a trusted SQL table alias (or empty string) supplied by the application.
pub fn excluded_libraries_clause(driver: DatabaseDriver, alias: &str) -> String {
    let prefix = if alias.is_empty() {
        String::new()
    } else {
        format!("{alias}.")
    };
    match driver {
        DatabaseDriver::Postgres => format!(
            r#"({prefix}"libraryName" IS NULL OR NOT ({prefix}"libraryName" = ANY(COALESCE((SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'), ARRAY[]::TEXT[]))))"#
        ),
        DatabaseDriver::Sqlite => format!(
            r#"({prefix}"libraryName" IS NULL OR {prefix}"libraryName" NOT IN (SELECT value FROM json_each((SELECT COALESCE(NULLIF("excludedLibraries",''), '[]') FROM "GlobalSettings" WHERE "id"='global')) WHERE value IS NOT NULL))"#
        ),
    }
}

/// Returns the SQL expression that matches a parent `Media` row to a child `Media` row
/// by internal ID or by either compact/dashed Jellyfin UUID spelling.
///
/// Server equality (`parent."serverId" = child."serverId"`) must be enforced by the caller.
pub fn parent_match_sql(parent: &str, child: &str, driver: DatabaseDriver) -> String {
    let parent_compact = format!(r#"REPLACE({parent}."jellyfinMediaId",'-','')"#);
    let child_compact = format!(r#"REPLACE({child}."parentId",'-','')"#);
    let hex_check = match driver {
        DatabaseDriver::Postgres => {
            format!(
                "{parent_compact} ~ '^[a-fA-F0-9]{{32}}$' AND {child_compact} ~ '^[a-fA-F0-9]{{32}}$'"
            )
        }
        DatabaseDriver::Sqlite => {
            format!(
                "{parent_compact} NOT GLOB '*[^a-fA-F0-9]*' AND {child_compact} NOT GLOB '*[^a-fA-F0-9]*'"
            )
        }
    };
    format!(
        r#"({parent}."id"={child}."parentId" OR {parent}."jellyfinMediaId"={child}."parentId" OR (LENGTH({parent_compact})=32 AND LENGTH({child_compact})=32 AND {hex_check} AND LOWER({parent_compact})=LOWER({child_compact})))"#
    )
}

/// Returns the SQL expression that resolves a media item's real display library name,
/// walking up scoped ancestors (max depth 64) when an episode/track lacks one.
///
/// `alias` must be a trusted SQL table alias supplied by the application.
pub fn library_name_sql(alias: &str, driver: DatabaseDriver) -> String {
    let own = recorded_library_sql(alias);
    let first_match = parent_match_sql("p", alias, driver);
    let recursive_match = parent_match_sql("p", "a", driver);
    let ancestor_recorded = recorded_library_sql("a");
    let final_recorded = recorded_library_sql("ancestors");
    format!(
        concat!(
            r#"COALESCE({own},(WITH RECURSIVE ancestors("id","serverId","parentId","libraryName","depth") AS ("#,
            "\n",
            r#" SELECT p."id",p."serverId",p."parentId",p."libraryName",1 FROM "Media" p WHERE p."serverId"={alias}."serverId" AND {first_match}"#,
            "\n",
            r#" UNION SELECT p."id",p."serverId",p."parentId",p."libraryName",a."depth"+1 FROM "Media" p JOIN ancestors a ON p."serverId"=a."serverId" AND {recursive_match} WHERE a."depth"<64 AND {ancestor_recorded} IS NULL"#,
            "\n",
            r#" ) SELECT "libraryName" FROM ancestors WHERE {final_recorded} IS NOT NULL ORDER BY "depth","id" LIMIT 1),'Unknown')"#
        ),
        own = own,
        alias = alias,
        first_match = first_match,
        recursive_match = recursive_match,
        ancestor_recorded = ancestor_recorded,
        final_recorded = final_recorded,
    )
}

fn recorded_library_sql(alias: &str) -> String {
    format!(
        r#"CASE WHEN LOWER(TRIM(COALESCE({alias}."libraryName",''))) IN ('','unknown','undefined','null','n/a','?') THEN NULL ELSE {alias}."libraryName" END"#
    )
}

/// Paginated media catalog list response (`internal/media.MediaListResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaListResult {
    /// Page of media item objects.
    pub media: Vec<serde_json::Value>,
    /// Total matching items across all pages.
    pub total: i64,
    /// Current 1-based page number.
    pub page: i32,
}

/// Media detail response with playback summary (`internal/media.MediaDetailResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDetailResult {
    /// Full media metadata object.
    pub media: serde_json::Value,
    /// Total playback sessions for this media item.
    pub total_plays: i64,
    /// Total watched duration in seconds.
    pub total_duration_s: i64,
    /// Recent playback session objects.
    pub recent_plays: Vec<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excluded_libraries_clause_matches_go_for_both_drivers() {
        let sqlite = excluded_libraries_clause(DatabaseDriver::Sqlite, "m");
        assert!(sqlite.starts_with(r#"(m."libraryName" IS NULL OR m."libraryName" NOT IN"#));
        assert!(sqlite.contains("json_each"));

        let pg = excluded_libraries_clause(DatabaseDriver::Postgres, "m");
        assert!(pg.starts_with(r#"(m."libraryName" IS NULL OR NOT (m."libraryName" = ANY"#));
        assert!(pg.contains("ARRAY[]::TEXT[]"));

        let bare = excluded_libraries_clause(DatabaseDriver::Sqlite, "");
        assert!(bare.starts_with(r#"("libraryName" IS NULL"#));
    }

    #[test]
    fn parent_match_sql_switches_regex_vs_glob_by_driver() {
        let sqlite = parent_match_sql("p", "m", DatabaseDriver::Sqlite);
        assert!(sqlite.contains("NOT GLOB '*[^a-fA-F0-9]*'"));

        let pg = parent_match_sql("p", "m", DatabaseDriver::Postgres);
        assert!(pg.contains("~ '^[a-fA-F0-9]{32}$'"));
    }

    #[test]
    fn media_dtos_serialize_with_exact_go_json_tags() {
        let detail = MediaDetailResult {
            media: serde_json::json!({"id": "m1"}),
            total_plays: 4,
            total_duration_s: 3600,
            recent_plays: vec![],
        };
        let value = serde_json::to_value(&detail).unwrap();
        assert_eq!(value["totalPlays"], 4);
        assert_eq!(value["totalDurationS"], 3600);
        assert!(value.get("recentPlays").is_some());
    }
}
