//! Who may open the monthly recap and publish it to Discord.
//!
//! Mirrors Go's `internal/api/newsletter_access.go`.

use chrono::{DateTime, Utc};
use jellytrack_auth::Principal;
use jellytrack_db::{Database, format_utc};

/// Audit action recorded after each publication; it also drives the daily limit.
pub const NEWSLETTER_POSTED_ACTION: &str = "newsletter.discord_posted";

/// Permissions of one caller on the monthly recap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewsletterPermissions {
    /// May open the recap.
    pub view: bool,
    /// May publish it to Discord.
    pub post: bool,
}

/// Reads the caller's permissions. Anything but an explicit setting keeps the
/// recap to administrators.
pub async fn newsletter_permissions(db: &Database, principal: &Principal) -> NewsletterPermissions {
    if principal.is_admin() {
        return NewsletterPermissions {
            view: true,
            post: true,
        };
    }
    let sql = r#"SELECT "newsletterAccess" FROM "GlobalSettings" WHERE "id"='global'"#;
    let access: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await,
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await,
    }
    .unwrap_or_default();
    let access = access.as_deref();
    NewsletterPermissions {
        view: matches!(access, Some("view" | "post")),
        post: access == Some("post"),
    }
}

/// Reports whether the recap was published to Discord since `since`.
pub async fn newsletter_posted_since(
    db: &Database,
    since: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(
                r#"SELECT EXISTS(SELECT 1 FROM "AdminAuditLog" WHERE "action"=? AND datetime("createdAt")>=datetime(?))"#,
            )
            .bind(NEWSLETTER_POSTED_ACTION)
            .bind(format_utc(since))
            .fetch_one(pool)
            .await
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(
                r#"SELECT EXISTS(SELECT 1 FROM "AdminAuditLog" WHERE "action"=$1 AND "createdAt">=$2)"#,
            )
            .bind(NEWSLETTER_POSTED_ACTION)
            .bind(since)
            .fetch_one(pool)
            .await
        }
    }
}
