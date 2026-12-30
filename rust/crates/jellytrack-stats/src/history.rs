//! Playback history SQL helpers.

/// Returns the SQL condition that excludes short "zapped" sessions (`< 60s`)
/// while always preserving completed downloads and currently active streams
/// (`endedAt IS NULL`).
///
/// Migration 010 indexes exactly this predicate: a different one stops using the index.
pub fn zapping_clause(alias: &str) -> String {
    let prefix = if alias.is_empty() {
        String::new()
    } else {
        format!("{alias}.")
    };
    format!(
        r#"({prefix}"eventSource" = 'download' OR {prefix}"durationWatched" >= 60 OR {prefix}"endedAt" IS NULL)"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zapping_clause_handles_aliased_and_unaliased_queries() {
        assert_eq!(
            zapping_clause("p"),
            r#"(p."eventSource" = 'download' OR p."durationWatched" >= 60 OR p."endedAt" IS NULL)"#
        );
        assert_eq!(
            zapping_clause(""),
            r#"("eventSource" = 'download' OR "durationWatched" >= 60 OR "endedAt" IS NULL)"#
        );
    }
}
