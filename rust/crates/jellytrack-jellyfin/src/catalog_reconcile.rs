//! Full-sync catalog replacement reconciliation and availability tracking.
//!
//! Mirrors Go's `internal/jellyfin/catalog_reconcile.go`:
//! - Matches replaced Jellyfin `Movie`/`Series` IDs strictly within a single server
//!   by unambiguous external provider IDs (`tmdb`, `imdb`, `tvdb`), never by title.
//! - Protects active streams, ambiguous matches, multi-version items, and other servers.
//! - Marks vanished items `isAvailable = 0` while preserving playback history.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use jellytrack_db::{Database, bind_query};
use sqlx::Row as _;

use crate::error::{JellyfinError, JellyfinResult};
use crate::identity::{catalog_key, is_compact_hex_uuid};
use crate::item_json::Item;

/// Extracts canonical external provider lookup keys for `Movie` and `Series` items.
///
/// Only `tmdb`, `imdb`, and `tvdb` identifiers are indexed; episodes and tracks
/// return an empty list so they are never merged across works.
pub fn provider_keys<S: BuildHasher>(kind: &str, ids: &HashMap<String, String, S>) -> Vec<String> {
    if kind != "Movie" && kind != "Series" {
        return Vec::new();
    }
    let mut keys = Vec::new();
    for (provider, value) in ids {
        let provider_norm = provider.trim().to_ascii_lowercase();
        let value_norm = value.trim().to_ascii_lowercase();
        if !value_norm.is_empty() && matches!(provider_norm.as_str(), "tmdb" | "imdb" | "tvdb") {
            keys.push(format!("{kind}:{provider_norm}:{value_norm}"));
        }
    }
    keys
}

/// Index mapping provider keys (`Movie:tmdb:123`) to catalog items for unambiguous matching.
#[derive(Debug, Clone, Default)]
pub struct ProviderIndex {
    candidates: HashMap<String, Vec<Item>>,
}

impl ProviderIndex {
    /// Builds a [`ProviderIndex`] from a slice of Jellyfin catalog items.
    pub fn new(items: &[Item]) -> Self {
        let mut candidates: HashMap<String, Vec<Item>> = HashMap::new();
        for item in items {
            for key in provider_keys(&item.item_type, &item.provider_ids) {
                candidates.entry(key).or_default().push(item.clone());
            }
        }
        Self { candidates }
    }

    /// Returns the single unambiguous matching item for `(kind, ids)`, or `None` if
    /// multiple versions exist or any shared provider identifier conflicts.
    pub fn match_item<S: BuildHasher>(
        &self,
        kind: &str,
        ids: &HashMap<String, String, S>,
    ) -> Option<&Item> {
        let mut matched: Option<&Item> = None;
        for key in provider_keys(kind, ids) {
            let Some(found) = self.candidates.get(&key) else {
                continue;
            };
            if found.len() > 1 {
                return None;
            }
            if let Some(candidate) = found.first() {
                if let Some(prev) = matched
                    && prev.id != candidate.id
                {
                    return None;
                }
                matched = Some(candidate);
            }
        }

        let candidate = matched?;
        if candidate.id.is_empty() {
            return None;
        }
        // Conflicting provider identifiers prevent an otherwise unique match.
        for (provider, value) in ids {
            if value.is_empty() {
                continue;
            }
            for (remote_provider, remote_value) in &candidate.provider_ids {
                if provider.eq_ignore_ascii_case(remote_provider)
                    && !remote_value.is_empty()
                    && !value.eq_ignore_ascii_case(remote_value)
                {
                    return None;
                }
            }
        }
        Some(candidate)
    }
}

struct ReplacementCandidate {
    id: String,
    old_remote_id: String,
    item: Item,
}

/// Reconciles replaced Jellyfin IDs on a full authoritative catalog fetch before upserting.
pub(crate) async fn reconcile_replacement_ids(
    db: &Database,
    server_id: &str,
    items: &[Item],
) -> JellyfinResult<()> {
    let mut present: HashSet<String> = HashSet::with_capacity(items.len());
    for item in items {
        present.insert(catalog_key(&item.id));
    }
    let index = ProviderIndex::new(items);

    let driver = db.driver();
    let select_sql = bind_query(
        r#"SELECT "id","jellyfinMediaId","type","providerIds" FROM "Media" WHERE "serverId"=?"#,
        driver,
    );
    let stored_rows: Vec<(String, String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query(&select_sql)
            .bind(server_id)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect(),
        Database::Postgres(pool) => sqlx::query(&select_sql)
            .bind(server_id)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect(),
    };

    let mut existing: HashSet<String> = HashSet::with_capacity(stored_rows.len());
    let mut candidates: Vec<ReplacementCandidate> = Vec::new();
    let mut match_counts: HashMap<String, usize> = HashMap::new();

    for (id, remote_id, kind, raw_providers) in stored_rows {
        let key = catalog_key(&remote_id);
        existing.insert(key.clone());
        if present.contains(&key) {
            continue;
        }
        let ids: HashMap<String, String> = serde_json::from_str(&raw_providers).unwrap_or_default();
        if let Some(matched) = index.match_item(&kind, &ids) {
            let target_key = catalog_key(&matched.id);
            *match_counts.entry(target_key).or_insert(0) += 1;
            candidates.push(ReplacementCandidate {
                id,
                old_remote_id: remote_id,
                item: matched.clone(),
            });
        }
    }

    match db {
        Database::Sqlite(pool) => {
            reconcile_replacements_sqlite(pool, server_id, &existing, &match_counts, &candidates)
                .await
        }
        Database::Postgres(pool) => {
            reconcile_replacements_postgres(pool, server_id, &existing, &match_counts, &candidates)
                .await
        }
    }
}

async fn reconcile_replacements_sqlite(
    pool: &sqlx::SqlitePool,
    server_id: &str,
    existing: &HashSet<String>,
    match_counts: &HashMap<String, usize>,
    candidates: &[ReplacementCandidate],
) -> JellyfinResult<()> {
    let mut tx = pool.begin().await?;
    for cand in candidates {
        let target_key = catalog_key(&cand.item.id);
        if match_counts.get(&target_key).copied().unwrap_or(0) != 1 {
            continue;
        }
        let active: i64 =
            sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=?"#)
                .bind(&cand.id)
                .fetch_one(&mut *tx)
                .await?;
        if active > 0 {
            continue;
        }

        if existing.contains(&target_key) {
            let target =
                resolve_existing_media_id_sqlite(&mut tx, server_id, &cand.item.id).await?;
            let target_active: i64 =
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=?"#)
                    .bind(&target)
                    .fetch_one(&mut *tx)
                    .await?;
            if target_active > 0 {
                continue;
            }
            let cross_server: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId" IN (?,?) AND "serverId"<>?"#,
            )
            .bind(&target)
            .bind(&cand.id)
            .bind(server_id)
            .fetch_one(&mut *tx)
            .await?;
            if cross_server > 0 {
                continue;
            }
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "mediaId"=? WHERE "mediaId"=? AND "serverId"=?"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(r#"UPDATE "Media" SET "parentId"=? WHERE "parentId"=? AND "serverId"=?"#)
                .bind(&cand.id)
                .bind(&target)
                .bind(server_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                r#"DELETE FROM "Media" WHERE "id"=? AND "serverId"=? AND NOT EXISTS(SELECT 1 FROM "PlaybackHistory" WHERE "mediaId"=?) AND NOT EXISTS(SELECT 1 FROM "ActiveStream" WHERE "mediaId"=?)"#,
            )
            .bind(&target)
            .bind(server_id)
            .bind(&target)
            .bind(&target)
            .execute(&mut *tx)
            .await?;
        }

        let updated = sqlx::query(
            r#"UPDATE "Media" SET "jellyfinMediaId"=? WHERE "id"=? AND "serverId"=? AND "jellyfinMediaId"=?"#,
        )
        .bind(&cand.item.id)
        .bind(&cand.id)
        .bind(server_id)
        .bind(&cand.old_remote_id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(JellyfinError::Sync(
                "media changed during replacement reconciliation; retry full synchronization"
                    .to_owned(),
            ));
        }

        sqlx::query(r#"UPDATE "Media" SET "parentId"=? WHERE "serverId"=? AND "parentId"=?"#)
            .bind(&cand.item.id)
            .bind(server_id)
            .bind(&cand.old_remote_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn resolve_existing_media_id_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    server_id: &str,
    remote_id: &str,
) -> JellyfinResult<String> {
    if let Some(found) = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=? AND "jellyfinMediaId"=?"#,
    )
    .bind(server_id)
    .bind(remote_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(found);
    }
    let compact = catalog_key(remote_id);
    if !is_compact_hex_uuid(&compact) {
        return Err(JellyfinError::Sqlx(sqlx::Error::RowNotFound));
    }
    let found = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=? AND LOWER(REPLACE("jellyfinMediaId",'-',''))=?"#,
    )
    .bind(server_id)
    .bind(&compact)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

async fn reconcile_replacements_postgres(
    pool: &sqlx::PgPool,
    server_id: &str,
    existing: &HashSet<String>,
    match_counts: &HashMap<String, usize>,
    candidates: &[ReplacementCandidate],
) -> JellyfinResult<()> {
    let mut tx = pool.begin().await?;
    for cand in candidates {
        let target_key = catalog_key(&cand.item.id);
        if match_counts.get(&target_key).copied().unwrap_or(0) != 1 {
            continue;
        }
        let active: i64 =
            sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=$1"#)
                .bind(&cand.id)
                .fetch_one(&mut *tx)
                .await?;
        if active > 0 {
            continue;
        }

        if existing.contains(&target_key) {
            let target =
                resolve_existing_media_id_postgres(&mut tx, server_id, &cand.item.id).await?;
            // Lock both rows in deterministic order to avoid deadlocks under concurrent syncs.
            let _ = sqlx::query(
                r#"SELECT "id" FROM "Media" WHERE "id" IN ($1,$2) ORDER BY "id" FOR UPDATE"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .fetch_all(&mut *tx)
            .await?;

            let target_active: i64 =
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=$1"#)
                    .bind(&target)
                    .fetch_one(&mut *tx)
                    .await?;
            if target_active > 0 {
                continue;
            }
            let cross_server: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId" IN ($1,$2) AND "serverId"<>$3"#,
            )
            .bind(&target)
            .bind(&cand.id)
            .bind(server_id)
            .fetch_one(&mut *tx)
            .await?;
            if cross_server > 0 {
                continue;
            }
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "mediaId"=$1 WHERE "mediaId"=$2 AND "serverId"=$3"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"UPDATE "Media" SET "parentId"=$1 WHERE "parentId"=$2 AND "serverId"=$3"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"DELETE FROM "Media" WHERE "id"=$1 AND "serverId"=$2 AND NOT EXISTS(SELECT 1 FROM "PlaybackHistory" WHERE "mediaId"=$3) AND NOT EXISTS(SELECT 1 FROM "ActiveStream" WHERE "mediaId"=$4)"#,
            )
            .bind(&target)
            .bind(server_id)
            .bind(&target)
            .bind(&target)
            .execute(&mut *tx)
            .await?;
        }

        let updated = sqlx::query(
            r#"UPDATE "Media" SET "jellyfinMediaId"=$1 WHERE "id"=$2 AND "serverId"=$3 AND "jellyfinMediaId"=$4"#,
        )
        .bind(&cand.item.id)
        .bind(&cand.id)
        .bind(server_id)
        .bind(&cand.old_remote_id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(JellyfinError::Sync(
                "media changed during replacement reconciliation; retry full synchronization"
                    .to_owned(),
            ));
        }

        sqlx::query(r#"UPDATE "Media" SET "parentId"=$1 WHERE "serverId"=$2 AND "parentId"=$3"#)
            .bind(&cand.item.id)
            .bind(server_id)
            .bind(&cand.old_remote_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn resolve_existing_media_id_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    server_id: &str,
    remote_id: &str,
) -> JellyfinResult<String> {
    if let Some(found) = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=$1 AND "jellyfinMediaId"=$2"#,
    )
    .bind(server_id)
    .bind(remote_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(found);
    }
    let compact = catalog_key(remote_id);
    if !is_compact_hex_uuid(&compact) {
        return Err(JellyfinError::Sqlx(sqlx::Error::RowNotFound));
    }
    let found = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=$1 AND LOWER(REPLACE("jellyfinMediaId",'-',''))=$2"#,
    )
    .bind(server_id)
    .bind(&compact)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

/// Updates `Media."isAvailable"` after a complete, authoritative catalog sync.
///
/// Missing items are archived (`isAvailable = 0`) while preserving playback history,
/// and other servers' rows are never touched.
pub(crate) async fn reconcile_presence(
    db: &Database,
    server_id: &str,
    items: &[Item],
) -> JellyfinResult<()> {
    let mut present: HashSet<String> = HashSet::with_capacity(items.len());
    for item in items {
        present.insert(catalog_key(&item.id));
    }
    let driver = db.driver();
    let select_sql = bind_query(
        r#"SELECT "id","jellyfinMediaId" FROM "Media" WHERE "serverId"=?"#,
        driver,
    );
    let update_sql = bind_query(
        r#"UPDATE "Media" SET "isAvailable"=? WHERE "id"=? AND "serverId"=? AND "isAvailable"<>?"#,
        driver,
    );

    match db {
        Database::Sqlite(pool) => {
            let rows: Vec<(String, String)> = sqlx::query(&select_sql)
                .bind(server_id)
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(|r| (r.get(0), r.get(1)))
                .collect();
            let mut tx = pool.begin().await?;
            for (id, remote_id) in rows {
                let available: i32 = i32::from(present.contains(&catalog_key(&remote_id)));
                sqlx::query(&update_sql)
                    .bind(available)
                    .bind(&id)
                    .bind(server_id)
                    .bind(available)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let rows: Vec<(String, String)> = sqlx::query(&select_sql)
                .bind(server_id)
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(|r| (r.get(0), r.get(1)))
                .collect();
            let mut tx = pool.begin().await?;
            for (id, remote_id) in rows {
                let available: i32 = i32::from(present.contains(&catalog_key(&remote_id)));
                sqlx::query(&update_sql)
                    .bind(available)
                    .bind(&id)
                    .bind(server_id)
                    .bind(available)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_matching_rejects_conflicts_and_multiple_versions() {
        let base = Item {
            id: "new".to_owned(),
            item_type: "Movie".to_owned(),
            provider_ids: HashMap::from([
                ("Tmdb".to_owned(), "123".to_owned()),
                ("Imdb".to_owned(), "tt1".to_owned()),
            ]),
            ..Item::default()
        };
        let second_version = Item {
            id: "version2".to_owned(),
            item_type: "Movie".to_owned(),
            provider_ids: HashMap::from([("Tmdb".to_owned(), "123".to_owned())]),
            ..Item::default()
        };

        let single = ProviderIndex::new(std::slice::from_ref(&base));
        assert!(
            single
                .match_item(
                    "Movie",
                    &HashMap::from([("tmdb".to_owned(), "123".to_owned())])
                )
                .is_some()
        );
        assert!(
            single
                .match_item(
                    "Movie",
                    &HashMap::from([
                        ("Tmdb".to_owned(), "123".to_owned()),
                        ("Imdb".to_owned(), "tt2".to_owned()),
                    ])
                )
                .is_none()
        );
        assert!(
            single
                .match_item(
                    "Episode",
                    &HashMap::from([("Tmdb".to_owned(), "123".to_owned())])
                )
                .is_none()
        );
        assert!(
            single
                .match_item(
                    "Series",
                    &HashMap::from([("Tmdb".to_owned(), "123".to_owned())])
                )
                .is_none()
        );

        let multi = ProviderIndex::new(&[base, second_version]);
        assert!(
            multi
                .match_item(
                    "Movie",
                    &HashMap::from([("Tmdb".to_owned(), "123".to_owned())])
                )
                .is_none()
        );
    }

    #[tokio::test]
    async fn replacement_protects_active_sessions_ambiguity_and_other_servers() {
        let test_db = jellytrack_db::TestDatabase::sqlite_memory().await.unwrap();
        let Database::Sqlite(pool) = test_db.db() else {
            panic!("expected sqlite");
        };

        for query in [
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','ja','A','http://a'),('b','jb','B','http://b')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","providerIds") VALUES('old','a','old','Film','Movie','{"Tmdb":"123"}'),('other','b','old','Other film','Movie','{"Tmdb":"123"}')"#,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','a','ju','User')"#,
            r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod") VALUES('active','a','session','u','old','DirectPlay')"#,
        ] {
            sqlx::query(query).execute(pool).await.unwrap();
        }

        let items = vec![Item {
            id: "new".to_owned(),
            item_type: "Movie".to_owned(),
            provider_ids: HashMap::from([("Tmdb".to_owned(), "123".to_owned())]),
            ..Item::default()
        }];

        // Active stream protects 'old' from replacement.
        reconcile_replacement_ids(&test_db, "a", &items)
            .await
            .unwrap();
        for id in ["old", "other"] {
            let remote: String =
                sqlx::query_scalar(r#"SELECT "jellyfinMediaId" FROM "Media" WHERE "id"=?"#)
                    .bind(id)
                    .fetch_one(pool)
                    .await
                    .unwrap();
            assert_eq!(remote, "old", "protected media id={id}");
        }

        // Ambiguous two local rows matching one remote item must also be left untouched.
        sqlx::query(r#"DELETE FROM "ActiveStream""#)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","providerIds") VALUES('second','a','second','Film','Movie','{"Tmdb":"123"}')"#,
        )
        .execute(pool)
        .await
        .unwrap();
        reconcile_replacement_ids(&test_db, "a", &items)
            .await
            .unwrap();
        for id in ["old", "other"] {
            let remote: String =
                sqlx::query_scalar(r#"SELECT "jellyfinMediaId" FROM "Media" WHERE "id"=?"#)
                    .bind(id)
                    .fetch_one(pool)
                    .await
                    .unwrap();
            assert_eq!(remote, "old", "ambiguous media id={id}");
        }

        // Presence reconciliation on server 'a' must never archive server 'b'.
        reconcile_presence(&test_db, "a", &[]).await.unwrap();
        let other_avail: i32 =
            sqlx::query_scalar(r#"SELECT "isAvailable" FROM "Media" WHERE "id"='other'"#)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(other_avail, 1);
    }
}
