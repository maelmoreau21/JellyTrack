//! Full-sync catalog replacement reconciliation and availability tracking.
//!
//! Mirrors Go's `internal/jellyfin/catalog_reconcile.go`:
//! - Matches replaced Jellyfin `Movie`/`Series` IDs strictly within a single server
//!   by unambiguous external provider IDs (`tmdb`, `imdb`, `tvdb`), never by title.
//! - Protects active streams, ambiguous matches, multi-version items, and other servers.
//! - Marks vanished items `isAvailable = 0` while preserving playback history.

mod db;
mod provider_index;

use std::collections::{HashMap, HashSet};

use jellytrack_db::{Database, bind_query};
use sqlx::Row as _;

use crate::error::JellyfinResult;
use crate::identity::catalog_key;
use crate::item_json::Item;

pub use provider_index::{ProviderIndex, provider_keys};

use db::{reconcile_replacements_postgres, reconcile_replacements_sqlite};

pub(super) struct ReplacementCandidate {
    pub(super) id: String,
    pub(super) old_remote_id: String,
    pub(super) new_remote_id: String,
}

/// Reconciles replaced Jellyfin IDs on a full authoritative catalog fetch before upserting.
pub(crate) async fn reconcile_replacement_ids(
    db: &Database,
    server_id: &str,
    items: &[&Item],
) -> JellyfinResult<()> {
    let mut present: HashSet<String> = HashSet::with_capacity(items.len());
    for item in items {
        present.insert(catalog_key(&item.id));
    }
    let index = ProviderIndex::new(items.iter().copied());

    let driver = db.driver();
    let select_sql = bind_query(
        r#"SELECT "id","jellyfinMediaId","type","providerIds" FROM "Media" WHERE "serverId"=?"#,
        driver,
    );
    let stored_rows: Vec<(String, String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*select_sql))
            .bind(server_id)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect(),
        Database::Postgres(pool) => sqlx::query(sqlx::AssertSqlSafe(&*select_sql))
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
                new_remote_id: matched.id.clone(),
            });
        }
    }
    if candidates.is_empty() {
        return Ok(());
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

/// Updates `Media."isAvailable"` after a complete, authoritative catalog sync.
///
/// Missing items are archived (`isAvailable = 0`) while preserving playback history,
/// and other servers' rows are never touched. Only rows whose availability changed
/// are written, so an unchanged catalog never takes the SQLite write lock.
pub(crate) async fn reconcile_presence(
    db: &Database,
    server_id: &str,
    items: &[&Item],
) -> JellyfinResult<()> {
    let mut present: HashSet<String> = HashSet::with_capacity(items.len());
    for item in items {
        present.insert(catalog_key(&item.id));
    }
    let driver = db.driver();
    let select_sql = bind_query(
        r#"SELECT "id","jellyfinMediaId","isAvailable" FROM "Media" WHERE "serverId"=?"#,
        driver,
    );
    let update_sql = bind_query(
        r#"UPDATE "Media" SET "isAvailable"=? WHERE "id"=? AND "serverId"=?"#,
        driver,
    );

    // Both drivers run the same statements; only the pool type differs.
    macro_rules! reconcile {
        ($pool:expr) => {{
            let rows: Vec<(String, String, i32)> =
                sqlx::query_as(sqlx::AssertSqlSafe(&*select_sql))
                    .bind(server_id)
                    .fetch_all($pool)
                    .await?;
            let changes = changed_availability(rows, &present);
            if !changes.is_empty() {
                let mut tx = $pool.begin().await?;
                for (id, available) in changes {
                    sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                        .bind(available)
                        .bind(id)
                        .bind(server_id)
                        .execute(&mut *tx)
                        .await?;
                }
                tx.commit().await?;
            }
        }};
    }
    match db {
        Database::Sqlite(pool) => reconcile!(pool),
        Database::Postgres(pool) => reconcile!(pool),
    }
    Ok(())
}

/// Keeps `(id, new availability)` for the `(id, remote id, availability)` rows
/// whose stored availability no longer matches the `present` catalog keys.
fn changed_availability(
    rows: Vec<(String, String, i32)>,
    present: &HashSet<String>,
) -> Vec<(String, i32)> {
    rows.into_iter()
        .filter_map(|(id, remote_id, stored)| {
            let available = i32::from(present.contains(&catalog_key(&remote_id)));
            (stored != available).then_some((id, available))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_media_whose_availability_changed_are_written() {
        let row = |id: &str, stored| (id.to_owned(), id.to_owned(), stored);
        let present = HashSet::from(["kept".to_owned(), "back".to_owned()]);
        let rows = vec![
            row("kept", 1),
            row("back", 0),
            row("lost", 1),
            row("old", 0),
        ];
        assert_eq!(
            changed_availability(rows, &present),
            [("back".to_owned(), 1), ("lost".to_owned(), 0)]
        );
    }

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

        let both = [base, second_version];
        let multi = ProviderIndex::new(&both);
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

        let items = Item {
            id: "new".to_owned(),
            item_type: "Movie".to_owned(),
            provider_ids: HashMap::from([("Tmdb".to_owned(), "123".to_owned())]),
            ..Item::default()
        };

        // Active stream protects 'old' from replacement.
        reconcile_replacement_ids(&test_db, "a", &[&items])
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
        reconcile_replacement_ids(&test_db, "a", &[&items])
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
