-- Date filters compare this column as text with RFC 3339 bounds. Rows written by
-- CURRENT_TIMESTAMP ("2026-01-02 03:04:05") sorted before every same-day bound.
UPDATE "PlaybackHistory" SET "startedAt" = replace("startedAt", ' ', 'T') || 'Z'
WHERE "startedAt" GLOB '????-??-?? ??:??:??';
