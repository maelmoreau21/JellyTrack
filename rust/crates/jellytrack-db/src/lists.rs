//! Cross-driver helpers for text lists and case-insensitive `LIKE` matching.
//!
//! Text lists are stored as native `TEXT[]` arrays in PostgreSQL and as JSON
//! array strings in SQLite.

use jellytrack_core::config::DatabaseDriver;

use crate::error::DbResult;

/// Driver-appropriate parameter representation for storing a string list column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListParam {
    /// Native PostgreSQL `TEXT[]` array parameter.
    Postgres(Vec<String>),
    /// SQLite JSON-encoded array string (e.g. `["Drama","Sci-Fi"]`).
    Sqlite(String),
}

/// Returns a SQL expression that selects a list column as JSON text on both
/// SQLite and PostgreSQL.
pub fn list_text(driver: DatabaseDriver, column: &str) -> String {
    match driver {
        DatabaseDriver::Postgres => format!("COALESCE(to_json({column})::text,'[]')"),
        DatabaseDriver::Sqlite => format!("COALESCE(NULLIF({column},''),'[]')"),
    }
}

/// Serializes a string slice as a JSON array string for SQLite list columns.
pub fn list_json(values: &[String]) -> DbResult<String> {
    Ok(serde_json::to_string(values)?)
}

/// Produces the driver-appropriate parameter value for storing a string list.
pub fn list_value(driver: DatabaseDriver, values: &[String]) -> DbResult<ListParam> {
    match driver {
        DatabaseDriver::Postgres => Ok(ListParam::Postgres(values.to_vec())),
        DatabaseDriver::Sqlite => Ok(ListParam::Sqlite(list_json(values)?)),
    }
}

/// Builds a case-insensitive substring match predicate using `?` as the pattern
/// placeholder (`ILIKE` on PostgreSQL, `LIKE` on SQLite) with `\` as escape.
///
/// Pair with [`contains_pattern`] for the bound pattern value.
pub fn contains_fold(driver: DatabaseDriver, expression: &str) -> String {
    match driver {
        DatabaseDriver::Postgres => format!(r"{expression} ILIKE ? ESCAPE '\'"),
        DatabaseDriver::Sqlite => format!(r"{expression} LIKE ? ESCAPE '\'"),
    }
}

/// Escapes `LIKE` wildcards (`\`, `%`, `_`) in user input and wraps it with `%`
/// for substring matching.
pub fn contains_pattern(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 2);
    escaped.push('%');
    for ch in text.chars() {
        match ch {
            '\\' => escaped.push_str(r"\\"),
            '%' => escaped.push_str(r"\%"),
            '_' => escaped.push_str(r"\_"),
            other => escaped.push(other),
        }
    }
    escaped.push('%');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_text_selects_json_on_both_databases() {
        assert_eq!(
            list_text(DatabaseDriver::Postgres, r#""genres""#),
            r#"COALESCE(to_json("genres")::text,'[]')"#
        );
        assert_eq!(
            list_text(DatabaseDriver::Sqlite, r#""genres""#),
            r#"COALESCE(NULLIF("genres",''),'[]')"#
        );
    }

    #[test]
    fn list_value_handles_empty_and_populated_lists() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(
            list_value(DatabaseDriver::Sqlite, &empty).unwrap(),
            ListParam::Sqlite("[]".to_owned())
        );
        assert_eq!(
            list_value(DatabaseDriver::Postgres, &empty).unwrap(),
            ListParam::Postgres(Vec::new())
        );

        let genres = vec!["Drama".to_owned(), "Sci-Fi".to_owned()];
        assert_eq!(
            list_value(DatabaseDriver::Sqlite, &genres).unwrap(),
            ListParam::Sqlite(r#"["Drama","Sci-Fi"]"#.to_owned())
        );
        assert_eq!(
            list_value(DatabaseDriver::Postgres, &genres).unwrap(),
            ListParam::Postgres(genres)
        );
    }

    #[test]
    fn contains_fold_and_pattern_escape_wildcards() {
        assert_eq!(
            contains_fold(DatabaseDriver::Postgres, r#""title""#),
            r#""title" ILIKE ? ESCAPE '\'"#
        );
        assert_eq!(
            contains_fold(DatabaseDriver::Sqlite, r#""title""#),
            r#""title" LIKE ? ESCAPE '\'"#
        );
        assert_eq!(contains_pattern(r"100%_a\b"), r"%100\%\_a\\b%");
        assert_eq!(contains_pattern(""), "%%");
    }
}
