-- Covers per-media play aggregation without reading full history rows.
-- The predicate is history.ZappingClause; keep both identical.
CREATE INDEX IF NOT EXISTS "PlaybackHistory_counted_media_idx" ON "PlaybackHistory"("mediaId", "serverId", "userId", "startedAt", "durationWatched", "playMethod")
WHERE ("eventSource" = 'download' OR "durationWatched" >= 60 OR "endedAt" IS NULL);

-- Covers per-user summaries (users list, profile) and per-user date order.
CREATE INDEX IF NOT EXISTS "PlaybackHistory_user_summary_idx" ON "PlaybackHistory"("userId", "serverId", "startedAt", "durationWatched", "playMethod", "clientName", "endedAt");

-- Each of these is a strict prefix of a longer index that serves the same
-- lookups; dropping them lightens every write and the database size.
DROP INDEX IF EXISTS "PlaybackHistory_serverId_idx";
DROP INDEX IF EXISTS "PlaybackHistory_userId_idx";
DROP INDEX IF EXISTS "PlaybackHistory_mediaId_idx";
DROP INDEX IF EXISTS "PlaybackHistory_startedAt_idx";
DROP INDEX IF EXISTS "PlaybackHistory_serverId_startedAt_idx";
DROP INDEX IF EXISTS "PlaybackHistory_userId_startedAt_idx";
