//! Transactional one-time proof redemption and personal account linking.

use chrono::{DateTime, Utc};
use jellytrack_db::{Database, format_utc, parse_time};

use crate::accounts::{proof_hash, recent_account};
use crate::error::AuthError;
use crate::password::random_base64url;
use crate::roles::Principal;

/// Maximum accounts that may be linked to a single person group.
const MAX_ACCOUNTS_PER_PERSON: i64 = 8;
/// Expected length of a 32-byte unpadded base64url proof code.
const EXPECTED_PROOF_CODE_LEN: usize = 43;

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
            // The write lock is taken up front: upgrading a read transaction fails at
            // once, without the busy timeout, when another writer commits in between.
            let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
            link_account_sqlite(&mut tx, db, &current.id, &hash, now, &now_str, &new_person)
                .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let linked: Result<(), AuthError> = async {
                let mut tx = pool.begin().await?;
                sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
                    .execute(&mut *tx)
                    .await?;
                link_account_postgres(&mut tx, db, &current.id, &hash, now, &now_str, &new_person)
                    .await?;
                Ok(tx.commit().await?)
            }
            .await;
            linked.map_err(conflict_to_retry)?;
        }
    }

    Ok(())
}

/// PostgreSQL aborts one of two conflicting links (serialization failure or deadlock):
/// nothing is broken, the person only has to try again.
fn conflict_to_retry(err: AuthError) -> AuthError {
    match err {
        AuthError::Sqlx(sqlx::Error::Database(cause))
            if matches!(cause.code().as_deref(), Some("40001" | "40P01")) =>
        {
            AuthError::LinkConflict("Réessayez l’association.".to_owned())
        }
        other => other,
    }
}

fn validate_proof_window(
    current_id: &str,
    target: &str,
    expires: &str,
    created: &str,
    revoked: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), AuthError> {
    let expiry = parse_time(expires).map_err(|_| {
        AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
    })?;
    if expiry <= now || target == current_id {
        return Err(AuthError::InvalidLinkProof(
            "Code expiré, révoqué ou compte identique.".to_owned(),
        ));
    }
    if let Some(revoked_str) = revoked
        && !revoked_str.is_empty()
    {
        let rev = parse_time(revoked_str)
            .map_err(|_| AuthError::InvalidLinkProof("Code révoqué.".to_owned()))?;
        let created_at = parse_time(created)
            .map_err(|_| AuthError::InvalidLinkProof("Code révoqué.".to_owned()))?;
        if created_at <= rev {
            return Err(AuthError::InvalidLinkProof("Code révoqué.".to_owned()));
        }
    }
    Ok(())
}

const PROOF_LOOKUP_SQL: &str = r#"SELECT p."accountId", p."expiresAt", CAST(s."createdAt" AS TEXT)
 FROM "AccountLinkProof" p
 JOIN "AuthSession" s ON s."id"=p."sessionId"
 JOIN "User" u ON u."id"=p."accountId"
 JOIN "Server" v ON v."id"=u."serverId"
 WHERE p."hash"=? AND u."isActive"=TRUE AND v."isActive"=TRUE AND s."expiresAt">?"#;

const REVOKED_AT_SQL: &str =
    r#"SELECT CAST("authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;

const INSERT_PERSON_SQL: &str = r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES(?,?,?) ON CONFLICT("accountId") DO NOTHING"#;
const GET_PERSON_SQL: &str = r#"SELECT "personId" FROM "PersonAccount" WHERE "accountId"=?"#;
const COUNT_PERSON_SQL: &str = r#"SELECT COUNT(*) FROM "PersonAccount" WHERE "personId"=?"#;
const REPARENT_PERSON_SQL: &str =
    r#"UPDATE "PersonAccount" SET "personId"=? WHERE "accountId"=? AND "personId"=?"#;
const DELETE_PROOF_SQL: &str = r#"DELETE FROM "AccountLinkProof" WHERE "hash"=?"#;

async fn link_account_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    db: &Database,
    current_id: &str,
    hash: &str,
    now: DateTime<Utc>,
    now_str: &str,
    new_person: &str,
) -> Result<(), AuthError> {
    let proof_sql = db.bind(PROOF_LOOKUP_SQL);
    let (target, expires, created): (String, String, String) =
        sqlx::query_as(sqlx::AssertSqlSafe(&*proof_sql))
            .bind(hash)
            .bind(now_str)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
            })?;

    let revoked: Option<String> = sqlx::query_scalar::<_, Option<String>>(REVOKED_AT_SQL)
        .fetch_optional(&mut **tx)
        .await?
        .flatten();
    validate_proof_window(
        current_id,
        &target,
        &expires,
        &created,
        revoked.as_deref(),
        now,
    )?;

    attach_person_sqlite(tx, db, current_id, &target, hash, now_str, new_person).await
}

async fn attach_person_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    db: &Database,
    current_id: &str,
    target: &str,
    hash: &str,
    now_str: &str,
    new_person: &str,
) -> Result<(), AuthError> {
    let insert_person_sql = db.bind(INSERT_PERSON_SQL);
    sqlx::query(sqlx::AssertSqlSafe(&*insert_person_sql))
        .bind(current_id)
        .bind(new_person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let get_person_sql = db.bind(GET_PERSON_SQL);
    let person: String = sqlx::query_scalar(sqlx::AssertSqlSafe(&*get_person_sql))
        .bind(current_id)
        .fetch_one(&mut **tx)
        .await?;
    let existing: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*get_person_sql))
        .bind(target)
        .fetch_optional(&mut **tx)
        .await?;

    let count_sql = db.bind(COUNT_PERSON_SQL);
    if let Some(ref existing_person) = existing
        && existing_person != &person
    {
        let members: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql))
            .bind(existing_person)
            .fetch_one(&mut **tx)
            .await?;
        if members != 1 {
            return Err(AuthError::LinkConflict(
                "Ce compte appartient déjà à une autre association. Dissociez-le d’abord."
                    .to_owned(),
            ));
        }
        sqlx::query(sqlx::AssertSqlSafe(db.bind(REPARENT_PERSON_SQL)))
            .bind(&person)
            .bind(target)
            .bind(existing_person)
            .execute(&mut **tx)
            .await?;
    }

    let account_count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql))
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

    sqlx::query(sqlx::AssertSqlSafe(&*insert_person_sql))
        .bind(target)
        .bind(&person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let res = sqlx::query(sqlx::AssertSqlSafe(db.bind(DELETE_PROOF_SQL)))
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

async fn link_account_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    db: &Database,
    current_id: &str,
    hash: &str,
    now: DateTime<Utc>,
    now_str: &str,
    new_person: &str,
) -> Result<(), AuthError> {
    let proof_sql = db.bind(PROOF_LOOKUP_SQL);
    let (target, expires, created): (String, String, String) =
        sqlx::query_as(sqlx::AssertSqlSafe(&*proof_sql))
            .bind(hash)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                AuthError::InvalidLinkProof("Code expiré, révoqué ou compte identique.".to_owned())
            })?;

    let revoked: Option<String> = sqlx::query_scalar::<_, Option<String>>(REVOKED_AT_SQL)
        .fetch_optional(&mut **tx)
        .await?
        .flatten();
    validate_proof_window(
        current_id,
        &target,
        &expires,
        &created,
        revoked.as_deref(),
        now,
    )?;

    attach_person_postgres(tx, db, current_id, &target, hash, now_str, new_person).await
}

async fn attach_person_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    db: &Database,
    current_id: &str,
    target: &str,
    hash: &str,
    now_str: &str,
    new_person: &str,
) -> Result<(), AuthError> {
    let insert_person_sql = db.bind(INSERT_PERSON_SQL);
    sqlx::query(sqlx::AssertSqlSafe(&*insert_person_sql))
        .bind(current_id)
        .bind(new_person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let get_person_sql = db.bind(GET_PERSON_SQL);
    let person: String = sqlx::query_scalar(sqlx::AssertSqlSafe(&*get_person_sql))
        .bind(current_id)
        .fetch_one(&mut **tx)
        .await?;
    let existing: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*get_person_sql))
        .bind(target)
        .fetch_optional(&mut **tx)
        .await?;

    let count_sql = db.bind(COUNT_PERSON_SQL);
    if let Some(ref existing_person) = existing
        && existing_person != &person
    {
        let members: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql))
            .bind(existing_person)
            .fetch_one(&mut **tx)
            .await?;
        if members != 1 {
            return Err(AuthError::LinkConflict(
                "Ce compte appartient déjà à une autre association. Dissociez-le d’abord."
                    .to_owned(),
            ));
        }
        sqlx::query(sqlx::AssertSqlSafe(db.bind(REPARENT_PERSON_SQL)))
            .bind(&person)
            .bind(target)
            .bind(existing_person)
            .execute(&mut **tx)
            .await?;
    }

    let account_count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql))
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

    sqlx::query(sqlx::AssertSqlSafe(&*insert_person_sql))
        .bind(target)
        .bind(&person)
        .bind(now_str)
        .execute(&mut **tx)
        .await?;

    let res = sqlx::query(sqlx::AssertSqlSafe(db.bind(DELETE_PROOF_SQL)))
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
