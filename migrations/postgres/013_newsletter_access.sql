-- Who besides administrators may open the monthly recap: 'admins' (nobody else),
-- 'view', or 'post' (view and publish it to Discord). Unknown values mean 'admins'.
ALTER TABLE "GlobalSettings" ADD COLUMN IF NOT EXISTS "newsletterAccess" TEXT NOT NULL DEFAULT 'admins';
