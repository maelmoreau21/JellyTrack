//! Playback history SQL helpers, completion buckets, and consolidation DTOs.
//!
//! Mirrors Go's `internal/history/history.go`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::StatsError;

/// Returns the SQL condition that excludes short "zapped" sessions (`< 60s`)
/// while always preserving completed downloads and currently active streams
/// (`endedAt IS NULL`).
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

/// Classifies a media item's cumulative completion status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompletionBucket {
    /// Media met or exceeded the completed threshold.
    Completed,
    /// Media met or exceeded the partial threshold.
    Partial,
    /// Media met or exceeded the abandoned threshold.
    Abandoned,
    /// Media fell below the abandoned threshold (or completion tracking is disabled).
    Skipped,
}

impl CompletionBucket {
    /// Returns the canonical lowercase string representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::Abandoned => "abandoned",
            Self::Skipped => "skipped",
        }
    }
}

impl fmt::Display for CompletionBucket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CompletionBucket {
    type Err = StatsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "completed" | "finished" => Ok(Self::Completed),
            "partial" | "almost" => Ok(Self::Partial),
            "abandoned" => Ok(Self::Abandoned),
            "skipped" => Ok(Self::Skipped),
            other => Err(StatsError::InvalidCompletionBucket(other.to_owned())),
        }
    }
}

/// Aggregated watch progress for a single user + server + media tuple.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CumulativeEntry {
    /// Composite key identifying this tuple.
    pub key: String,
    /// Server record ID.
    pub server_id: String,
    /// User record ID.
    pub user_id: String,
    /// Media record ID.
    pub media_id: String,
    /// Media display title.
    pub media_title: String,
    /// Media type (e.g. `"Movie"`, `"Episode"`).
    pub media_type: String,
    /// Total seconds watched across sessions.
    pub duration_watched: i64,
    /// Media runtime in seconds.
    pub media_duration_s: i64,
    /// Clamped completion percentage (`0.0..=100.0`).
    pub percent: f64,
    /// Resulting completion bucket.
    pub bucket: CompletionBucket,
}

/// Summary of consolidated playback history entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidationResult {
    /// Number of merged clusters.
    pub merged_count: i64,
    /// Number of duplicate rows deleted.
    pub deleted_count: i64,
    /// Net watch duration gained/consolidated in seconds.
    pub duration_gained: i64,
    /// Whether the operation ran in dry-run mode.
    pub dry_run: bool,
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

    #[test]
    fn cumulative_entry_and_consolidation_json_parity() -> Result<(), serde_json::Error> {
        let entry = CumulativeEntry {
            key: "u1:s1:m1".to_owned(),
            server_id: "s1".to_owned(),
            user_id: "u1".to_owned(),
            media_id: "m1".to_owned(),
            media_title: "Inception".to_owned(),
            media_type: "Movie".to_owned(),
            duration_watched: 3600,
            media_duration_s: 7200,
            percent: 50.0,
            bucket: CompletionBucket::Partial,
        };
        let encoded = serde_json::to_value(&entry)?;
        assert_eq!(encoded["serverId"], "s1");
        assert_eq!(encoded["userId"], "u1");
        assert_eq!(encoded["mediaId"], "m1");
        assert_eq!(encoded["mediaTitle"], "Inception");
        assert_eq!(encoded["mediaType"], "Movie");
        assert_eq!(encoded["durationWatched"], 3600);
        assert_eq!(encoded["mediaDurationS"], 7200);
        assert_eq!(encoded["percent"], 50.0);
        assert_eq!(encoded["bucket"], "partial");

        let cons = ConsolidationResult {
            merged_count: 2,
            deleted_count: 3,
            duration_gained: 900,
            dry_run: true,
        };
        let cons_val = serde_json::to_value(&cons)?;
        assert_eq!(cons_val["mergedCount"], 2);
        assert_eq!(cons_val["deletedCount"], 3);
        assert_eq!(cons_val["durationGained"], 900);
        assert_eq!(cons_val["dryRun"], true);
        Ok(())
    }
}
