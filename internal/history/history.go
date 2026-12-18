// Package history provides playback history queries, deduplication, consolidation, and cumulative completion logic.
package history

import (
	"fmt"
)

// ZappingClause returns the SQL condition that excludes short "zapped" sessions (<60s)
// while always preserving completed downloads and currently active streams (endedAt is null).
func ZappingClause(alias string) string {
	if alias != "" {
		alias += "."
	}
	return fmt.Sprintf(`(%s"eventSource" = 'download' OR %s"durationWatched" >= 60 OR %s"endedAt" IS NULL)`, alias, alias, alias)
}

// CompletionBucket classifies a media item's completion status.
type CompletionBucket string

const (
	BucketCompleted CompletionBucket = "completed"
	BucketPartial   CompletionBucket = "partial"
	BucketAbandoned CompletionBucket = "abandoned"
	BucketSkipped   CompletionBucket = "skipped"
)

// CumulativeEntry stores aggregated watch progress for a single user + server + media tuple.
type CumulativeEntry struct {
	Key             string           `json:"key"`
	ServerID        string           `json:"serverId"`
	UserID          string           `json:"userId"`
	MediaID         string           `json:"mediaId"`
	MediaTitle      string           `json:"mediaTitle"`
	MediaType       string           `json:"mediaType"`
	DurationWatched int64            `json:"durationWatched"` // total seconds watched across sessions
	MediaDurationS  int64            `json:"mediaDurationS"`  // media runtime in seconds
	Percent         float64          `json:"percent"`
	Bucket          CompletionBucket `json:"bucket"`
}

// ConsolidationResult provides details on the consolidated playback history entries.
type ConsolidationResult struct {
	MergedCount    int   `json:"mergedCount"`
	DeletedCount   int   `json:"deletedCount"`
	DurationGained int64 `json:"durationGained"`
	DryRun         bool  `json:"dryRun"`
}
