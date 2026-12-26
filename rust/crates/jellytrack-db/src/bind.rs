//! Driver-aware SQL placeholder rebinding (`?` -> `$1, $2, ...` for PostgreSQL).

use std::borrow::Cow;
use std::fmt::Write as _;

use jellytrack_core::config::DatabaseDriver;

/// Converts positional `?` placeholders to PostgreSQL `$1`, `$2`, ... while leaving
/// `?` inside quoted literals (including escaped `''` / `""`) untouched.
///
/// SQLite queries, and PostgreSQL queries without placeholders, are returned as is.
pub fn bind_query<'a>(query: impl Into<Cow<'a, str>>, driver: DatabaseDriver) -> Cow<'a, str> {
    let query = query.into();
    if driver != DatabaseDriver::Postgres || !query.contains('?') {
        return query;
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

    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_returns_borrowed_without_allocation() {
        let query = r#"SELECT '?', "?" FROM t WHERE a = ? AND b = ?"#;
        let bound = bind_query(query, DatabaseDriver::Sqlite);
        assert!(matches!(bound, Cow::Borrowed(_)));
        assert_eq!(bound, query);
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
    fn postgres_handles_empty_and_placeholder_free_queries_without_allocation() {
        assert!(matches!(
            bind_query("", DatabaseDriver::Postgres),
            Cow::Borrowed("")
        ));
        assert!(matches!(
            bind_query("SELECT 1", DatabaseDriver::Postgres),
            Cow::Borrowed("SELECT 1")
        ));
    }
}
