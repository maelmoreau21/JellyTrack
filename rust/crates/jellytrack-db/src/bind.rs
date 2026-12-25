//! Driver-aware SQL placeholder rebinding (`?` -> `$1, $2, ...` for PostgreSQL).

use std::fmt::Write as _;

use jellytrack_core::config::DatabaseDriver;

/// Converts positional `?` placeholders to PostgreSQL `$1`, `$2`, ... placeholders
/// while leaving `?` characters inside single-quoted string literals and
/// double-quoted identifier literals (including escaped `''` / `""`) untouched.
///
/// For SQLite, returns the query unchanged.
pub fn bind_query(query: &str, driver: DatabaseDriver) -> String {
    if driver != DatabaseDriver::Postgres {
        return query.to_owned();
    }

    let mut out = String::with_capacity(query.len() + 8);
    let mut quote: Option<char> = None;
    let mut parameter: usize = 0;
    let mut chars = query.chars().peekable();

    while let Some(ch) = chars.next() {
        if let Some(active_quote) = quote {
            out.push(ch);
            if ch == active_quote {
                if chars.peek() == Some(&active_quote) {
                    if let Some(escaped) = chars.next() {
                        out.push(escaped);
                    }
                } else {
                    quote = None;
                }
            }
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            out.push(ch);
            continue;
        }

        if ch == '?' {
            parameter += 1;
            let _ = write!(out, "${parameter}");
            continue;
        }

        out.push(ch);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_returns_query_unchanged() {
        let query = r#"SELECT '?', "?" FROM t WHERE a = ? AND b = ?"#;
        assert_eq!(bind_query(query, DatabaseDriver::Sqlite), query);
    }

    #[test]
    fn postgres_replaces_only_unquoted_placeholders() {
        let query = r#"SELECT '?', "?" FROM t WHERE a = ? AND b = ?"#;
        let expected = r#"SELECT '?', "?" FROM t WHERE a = $1 AND b = $2"#;
        assert_eq!(bind_query(query, DatabaseDriver::Postgres), expected);
    }

    #[test]
    fn postgres_preserves_escaped_quotes_and_utf8() {
        let query = r#"SELECT 'it''s ? café', "col""?" FROM t WHERE a = ? AND b = ? AND c = ?"#;
        let expected =
            r#"SELECT 'it''s ? café', "col""?" FROM t WHERE a = $1 AND b = $2 AND c = $3"#;
        assert_eq!(bind_query(query, DatabaseDriver::Postgres), expected);
    }

    #[test]
    fn postgres_handles_empty_and_placeholder_free_queries() {
        assert_eq!(bind_query("", DatabaseDriver::Postgres), "");
        assert_eq!(bind_query("SELECT 1", DatabaseDriver::Postgres), "SELECT 1");
    }
}
