//! Voluntary personal account linking, one-time ownership proofs, and unlinking.
//!
//! Mirrors Go's `internal/auth/accounts.go`. Linked accounts are strictly explicit
//! associations via `"PersonAccount"` (never name/email matches), and permissions
//! remain strictly those of the active session.

use chrono::{Duration, Utc};
use jellytrack_core::security::sha256_hex;
use jellytrack_db::{Database, format_utc, parse_time};
use serde::{Deserialize, Serialize};

use crate::error::AuthError;
use crate::identity::{AccountIdentity, resolve_account};
use crate::password::random_base64url;
use crate::roles::Principal;

/// Maximum accounts that may be linked to a single person group.
const MAX_ACCOUNTS_PER_PERSON: i64 = 8;
/// Maximum session age for generating or redeeming link proofs (10 minutes).
const RECENT_AUTH_WINDOW_MINS: i64 = 10;
/// Validity period for a generated one-time ownership proof (5 minutes / 300 seconds).
const PROOF_TTL_SECS: i64 = 300;
/// Expected length of a 32-byte unpadded base64url proof code.
const EXPECTED_PROOF_CODE_LEN: usize = 43;

/// Public API view of an account returned by `GET /api/me/accounts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedAccountView {
    /// JellyTrack internal user ID.
    pub id: String,
    /// Owning JellyTrack server ID.
    pub server_id: String,
    /// Display username on that server.
    pub username: String,
    /// Owning server name.
    pub server_name: String,
    /// Whether this account is the active session's current account.
    pub current: bool,
}

/// Response returned by `POST /api/me/accounts/proof`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountProof {
    /// One-time 43-character base64url proof token.
    pub code: String,
    /// Lifetime in seconds (300).
    pub expires_in: i64,
}

/// Computes the SHA-256 hex digest stored in `"AccountLinkProof"."hash"`.
pub fn proof_hash(value: &str) -> String {
    sha256_hex(value.as_bytes())
}

/// Returns all accounts explicitly linked to `principal`'s current account (including
/// the current account itself).
///
/// Mirrors Go's `LinkedAccounts`.
pub async fn linked_accounts(
    db: &Database,
    principal: &Principal,
) -> Result<Vec<AccountIdentity>, AuthError> {
    let current = resolve_account(db, principal).await?;
    let query = db.bind(
        r#"SELECT u."id", u."serverId", u."jellyfinUserId", u."username", s."name"
 FROM "User" u JOIN "Server" s ON s."id"=u."serverId"
 WHERE u."isActive"=TRUE AND s."isActive"=TRUE AND
 (u."id"=? OR u."id" IN (SELECT a."accountId" FROM "PersonAccount" a WHERE a."personId"=(SELECT "personId" FROM "PersonAccount" WHERE "accountId"=?)))
 ORDER BY s."name", u."id""#,
    );

    let rows: Vec<(String, String, String, String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&query)
                .bind(&current.id)
                .bind(&current.id)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&query)
                .bind(&current.id)
                .bind(&current.id)
                .fetch_all(pool)
                .await?
        }
    };

    Ok(rows
        .into_iter()
        .map(
            |(id, server_id, jellyfin_user_id, username, server_name)| AccountIdentity {
                id,
                server_id,
                jellyfin_user_id,
                username,
                server_name,
            },
        )
        .collect())
}

/// Verifies that the principal's session was created within the last 10 minutes and
/// resolves its current Jellyfin account.
pub async fn recent_account(
    db: &Database,
    principal: &Principal,
) -> Result<AccountIdentity, AuthError> {
    let query = db.bind(r#"SELECT CAST("createdAt" AS TEXT) FROM "AuthSession" WHERE "id"=?"#);
    let created: Option<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&query)
                .bind(principal.session_id())
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&query)
                .bind(principal.session_id())
                .fetch_optional(pool)
                .await?
        }
    };

    let created_str = created.ok_or(AuthError::SessionNotRecent)?;
    let created_at = parse_time(&created_str).map_err(|_| AuthError::SessionNotRecent)?;
    if Utc::now().signed_duration_since(created_at) > Duration::minutes(RECENT_AUTH_WINDOW_MINS) {
        return Err(AuthError::SessionNotRecent);
    }

    resolve_account(db, principal).await
}

/// Generates and stores a one-time 5-minute ownership proof for `principal`'s current account.
pub async fn create_account_proof(
    db: &Database,
    principal: &Principal,
) -> Result<AccountProof, AuthError> {
    let account = recent_account(db, principal).await?;
    let code = random_base64url(32);
    let now = Utc::now();
    let now_str = format_utc(now);
    let expires_str = format_utc(now + Duration::seconds(PROOF_TTL_SECS));
    let hash = proof_hash(&code);

    let delete_sql =
        db.bind(r#"DELETE FROM "AccountLinkProof" WHERE "accountId"=? OR "expiresAt"<?"#);
    let insert_sql = db.bind(
        r#"INSERT INTO "AccountLinkProof"("hash","accountId","sessionId","expiresAt") VALUES(?,?,?,?)"#,
    );

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(&delete_sql)
                .bind(&account.id)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;
            sqlx::query(&insert_sql)
                .bind(&hash)
                .bind(&account.id)
                .bind(principal.session_id())
                .bind(&expires_str)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(&delete_sql)
                .bind(&account.id)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;
            sqlx::query(&insert_sql)
                .bind(&hash)
                .bind(&account.id)
                .bind(principal.session_id())
                .bind(&expires_str)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
    }

    Ok(AccountProof {
        code,
        expires_in: PROOF_TTL_SECS,
    })
}

/// Links the account identified by one-time proof `code` to `principal`'s current account.
pub async fn link_account(
    db: &Database,
    principal: &Principal,
    code: &str,
) -> Result<(), AuthError> {
    let current = recent_account(db, principal).await?;
    if code.len() != EXPECTED_PROOF_CODE_LEN {
        return Err(AuthError::InvalidLinkProof("Code invalide.".to_owned()));
    }

    let hash = proof_hash(code);
    let now = Utc::now();
    let now_str = format_utc(now);
    let new_person = random_base64url(24);

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            link_account_sqlite(&mut tx, db, &current.id, &hash, now, &now_str, &new_person)
                .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
                .execute(&mut *tx)
                .await?;
            link_account_postgres(&mut tx, db, &current.id, &hash, now, &now_str, &new_person)
                .await?;
            tx.commit().await?;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn link_account_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    db: &Database,
    current_id: &str,
    hash: &str,
    now: chrono::DateTime<Utc>,
    now_str: &str,
    new_person: &str,
) -> Result<(), AuthError> {
    let proof_sql = db.bind(
        r#"SELECT p."accountId", p."expiresAt", CAST(s."createdAt" AS TEXT)
 FROM "AccountLinkProof" p
 JOIN "AuthSession" s ON s."id"=p."sessionId"
 JOIN "User" u ON u."id"=p."accountId"
 JOIN "Server" v ON v."id"=u."serverId"
 WHERE p."hash"=? AND u."isActive"=TRUE AND v."isActive"=TRUE AND s."expiresAt">?"#,
    );
    let row: Option<(String, String, String)> = sqlx::query_as(&proof_sql)
        .bind(hash)
        .bind(now_str)
        .fetch_optional(&mut **tx)
        .await?;

    let (target, expires, created) = row.ok_or_else(|| {
        AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
    })?;
    let expiry = parse_time(&expires).map_err(|_| {
        AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
    })?;
    if expiry <= now || target == current_id {
        return Err(AuthError::InvalidLinkProof(
            "Code expiré, révoqué ou compte identique.".to_owned(),
        ));
    }

    let revoked: Option<Option<String>> = sqlx::query_scalar(
        r#"SELECT CAST("authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#,
    )
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(Some(revoked_str)) = revoked
        && !revoked_str.is_empty()
    {
        let rev = parse_time(&revoked_str)
            .map_err(|_| AuthError::InvalidLinkProof("Code révoqué.".to_owned()))?;
        let created_at = parse_time(&created)
            .map_err(|_| AuthError::InvalidLinkProof("Code révoqué.".to_owned()))?;
        if created_at <= rev {
            return Err(AuthError::InvalidLinkProof("Code révoqué.".to_owned()));
        }
    }

    let insert_person_sql = db.bind(
        r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES(?,?,?) ON CONFLICT("accountId") DO NOTHING"#,
    );
    sqlx::query(&insert_person_sql)
        .bind(current_id)
        .bind(new_person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let get_person_sql = db.bind(r#"SELECT "personId" FROM "PersonAccount" WHERE "accountId"=?"#);
    let person: String = sqlx::query_scalar(&get_person_sql)
        .bind(current_id)
        .fetch_one(&mut **tx)
        .await?;

    let existing: Option<String> = sqlx::query_scalar(&get_person_sql)
        .bind(&target)
        .fetch_optional(&mut **tx)
        .await?;

    let count_sql = db.bind(r#"SELECT COUNT(*) FROM "PersonAccount" WHERE "personId"=?"#);
    if let Some(ref existing_person) = existing
        && existing_person != &person
    {
        let members: i64 = sqlx::query_scalar(&count_sql)
            .bind(existing_person)
            .fetch_one(&mut **tx)
            .await?;
        if members != 1 {
            return Err(AuthError::LinkConflict(
                "Ce compte appartient déjà à une autre association. Dissociez-le d’abord."
                    .to_owned(),
            ));
        }
        let reparent_sql = db.bind(
            r#"UPDATE "PersonAccount" SET "personId"=? WHERE "accountId"=? AND "personId"=?"#,
        );
        sqlx::query(&reparent_sql)
            .bind(&person)
            .bind(&target)
            .bind(existing_person)
            .execute(&mut **tx)
            .await?;
    }

    let account_count: i64 = sqlx::query_scalar(&count_sql)
        .bind(&person)
        .fetch_one(&mut **tx)
        .await?;
    if (existing.is_none() && account_count >= MAX_ACCOUNTS_PER_PERSON)
        || account_count > MAX_ACCOUNTS_PER_PERSON
    {
        return Err(AuthError::LinkConflict(
            "Huit comptes maximum par personne.".to_owned(),
        ));
    }

    sqlx::query(&insert_person_sql)
        .bind(&target)
        .bind(&person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let delete_proof_sql = db.bind(r#"DELETE FROM "AccountLinkProof" WHERE "hash"=?"#);
    let res = sqlx::query(&delete_proof_sql)
        .bind(hash)
        .execute(&mut **tx)
        .await?;
    if res.rows_affected() != 1 {
        return Err(AuthError::LinkConflict(
            "Réessayez avec un nouveau code.".to_owned(),
        ));
    }

    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn link_account_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    db: &Database,
    current_id: &str,
    hash: &str,
    now: chrono::DateTime<Utc>,
    now_str: &str,
    new_person: &str,
) -> Result<(), AuthError> {
    let proof_sql = db.bind(
        r#"SELECT p."accountId", p."expiresAt", CAST(s."createdAt" AS TEXT)
 FROM "AccountLinkProof" p
 JOIN "AuthSession" s ON s."id"=p."sessionId"
 JOIN "User" u ON u."id"=p."accountId"
 JOIN "Server" v ON v."id"=u."serverId"
 WHERE p."hash"=? AND u."isActive"=TRUE AND v."isActive"=TRUE AND s."expiresAt">?"#,
    );
    let row: Option<(String, String, String)> = sqlx::query_as(&proof_sql)
        .bind(hash)
        .bind(now)
        .fetch_optional(&mut **tx)
        .await?;

    let (target, expires, created) = row.ok_or_else(|| {
        AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
    })?;
    let expiry = parse_time(&expires).map_err(|_| {
        AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
    })?;
    if expiry <= now || target == current_id {
        return Err(AuthError::InvalidLinkProof(
            "Code expiré, révoqué ou compte identique.".to_owned(),
        ));
    }

    let revoked: Option<Option<String>> = sqlx::query_scalar(
        r#"SELECT CAST("authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#,
    )
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(Some(revoked_str)) = revoked
        && !revoked_str.is_empty()
    {
        let rev = parse_time(&revoked_str)
            .map_err(|_| AuthError::InvalidLinkProof("Code révoqué.".to_owned()))?;
        let created_at = parse_time(&created)
            .map_err(|_| AuthError::InvalidLinkProof("Code révoqué.".to_owned()))?;
        if created_at <= rev {
            return Err(AuthError::InvalidLinkProof("Code révoqué.".to_owned()));
        }
    }

    let insert_person_sql = db.bind(
        r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES(?,?,?) ON CONFLICT("accountId") DO NOTHING"#,
    );
    sqlx::query(&insert_person_sql)
        .bind(current_id)
        .bind(new_person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let get_person_sql = db.bind(r#"SELECT "personId" FROM "PersonAccount" WHERE "accountId"=?"#);
    let person: String = sqlx::query_scalar(&get_person_sql)
        .bind(current_id)
        .fetch_one(&mut **tx)
        .await?;

    let existing: Option<String> = sqlx::query_scalar(&get_person_sql)
        .bind(&target)
        .fetch_optional(&mut **tx)
        .await?;

    let count_sql = db.bind(r#"SELECT COUNT(*) FROM "PersonAccount" WHERE "personId"=?"#);
    if let Some(ref existing_person) = existing
        && existing_person != &person
    {
        let members: i64 = sqlx::query_scalar(&count_sql)
            .bind(existing_person)
            .fetch_one(&mut **tx)
            .await?;
        if members != 1 {
            return Err(AuthError::LinkConflict(
                "Ce compte appartient déjà à une autre association. Dissociez-le d’abord."
                    .to_owned(),
            ));
        }
        let reparent_sql = db.bind(
            r#"UPDATE "PersonAccount" SET "personId"=? WHERE "accountId"=? AND "personId"=?"#,
        );
        sqlx::query(&reparent_sql)
            .bind(&person)
            .bind(&target)
            .bind(existing_person)
            .execute(&mut **tx)
            .await?;
    }

    let account_count: i64 = sqlx::query_scalar(&count_sql)
        .bind(&person)
        .fetch_one(&mut **tx)
        .await?;
    if (existing.is_none() && account_count >= MAX_ACCOUNTS_PER_PERSON)
        || account_count > MAX_ACCOUNTS_PER_PERSON
    {
        return Err(AuthError::LinkConflict(
            "Huit comptes maximum par personne.".to_owned(),
        ));
    }

    sqlx::query(&insert_person_sql)
        .bind(&target)
        .bind(&person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let delete_proof_sql = db.bind(r#"DELETE FROM "AccountLinkProof" WHERE "hash"=?"#);
    let res = sqlx::query(&delete_proof_sql)
        .bind(hash)
        .execute(&mut **tx)
        .await?;
    if res.rows_affected() != 1 {
        return Err(AuthError::LinkConflict(
            "Réessayez avec un nouveau code.".to_owned(),
        ));
    }

    Ok(())
}

/// Removes `target_id` from `principal`'s personal account group and invalidates any
/// pending ownership proofs for `target_id`.
pub async fn unlink_account(
    db: &Database,
    principal: &Principal,
    target_id: &str,
) -> Result<(), AuthError> {
    let current = recent_account(db, principal).await?;
    let unlink_sql = db.bind(
        r#"DELETE FROM "PersonAccount" WHERE "accountId"=? AND "personId"=(SELECT "personId" FROM "PersonAccount" WHERE "accountId"=?)"#,
    );
    let delete_proofs_sql = db.bind(r#"DELETE FROM "AccountLinkProof" WHERE "accountId"=?"#);

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            let res = sqlx::query(&unlink_sql)
                .bind(target_id)
                .bind(&current.id)
                .execute(&mut *tx)
                .await?;
            if res.rows_affected() != 1 {
                return Err(AuthError::LinkNotFound);
            }
            sqlx::query(&delete_proofs_sql)
                .bind(target_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
                .execute(&mut *tx)
                .await?;
            let res = sqlx::query(&unlink_sql)
                .bind(target_id)
                .bind(&current.id)
                .execute(&mut *tx)
                .await?;
            if res.rows_affected() != 1 {
                return Err(AuthError::LinkNotFound);
            }
            sqlx::query(&delete_proofs_sql)
                .bind(target_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
    }

    Ok(())
}
