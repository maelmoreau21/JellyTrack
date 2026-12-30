-- Media server family. Only 'jellyfin' is served today; Emby and Plex rows will
-- reuse the same tables, keyed by "serverId".
ALTER TABLE "Server" ADD COLUMN IF NOT EXISTS "provider" TEXT NOT NULL DEFAULT 'jellyfin';
