-- Furthest point reached, to tell a finished title from the same half watched twice.
-- NULL for playbacks recorded before: they keep being judged on their duration only.
ALTER TABLE "PlaybackHistory" ADD COLUMN "maxPositionMs" INTEGER;
