//! Planning and transactional application of SQLite library-name & resolution
//! repairs.

use std::collections::{HashMap, HashSet};

use jellytrack_core::security::validate_safe_server_url;
use jellytrack_jellyfin::{
    Client as JellyfinClient, Item, ProviderIndex, is_legacy_server_alias, item_resolution,
};
use jellytrack_stats::normalize_resolution;
use sqlx::SqlitePool;

use super::LibraryRepairDiagnostic;

type RepairMediaRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
);

pub(super) struct LibraryRepairChange {
    pub id: String,
    pub server: String,
    pub remote: String,
    pub before: Option<String>,
    pub after: String,
    pub before_resolution: Option<String>,
    pub after_resolution: String,
}

pub(super) struct LibraryRepairServerChange {
    pub id: String,
    pub before: String,
    pub after: String,
}

fn is_imported_repair_identity(stored: &str) -> bool {
    let Some(num) = stored.strip_prefix("imported-server-") else {
        return false;
    };
    let bytes = num.as_bytes();
    !bytes.is_empty()
        && matches!(bytes[0], b'1'..=b'9')
        && bytes[1..].iter().all(u8::is_ascii_digit)
}

fn provisional_repair_identity(id: &str, stored: &str) -> bool {
    let trimmed = stored.trim();
    trimmed.is_empty()
        || is_legacy_server_alias(trimmed)
        || repair_remote_id(trimmed) == repair_remote_id(id)
        || is_imported_repair_identity(trimmed)
}

/// Normalizes 32-hex UUIDs to compact lowercase, preserving arbitrary remote IDs.
fn repair_remote_id(id: &str) -> String {
    let trimmed = id.trim();
    let compact = trimmed.replace('-', "");
    if compact.len() == 32 && compact.bytes().all(|b| b.is_ascii_hexdigit()) {
        return compact.to_ascii_lowercase();
    }
    trimmed.to_owned()
}

/// Everything a repair run would change, plus the media it cannot identify.
#[derive(Default)]
pub(super) struct LibraryRepairPlan {
    pub changes: Vec<LibraryRepairChange>,
    pub identities: Vec<LibraryRepairServerChange>,
    pub unresolved: Vec<LibraryRepairDiagnostic>,
}

type RepairServerRow = (String, String, String, String);

pub(super) async fn plan_library_repair(pool: &SqlitePool) -> Result<LibraryRepairPlan, String> {
    let servers: Vec<RepairServerRow> = sqlx::query_as(
        r#"SELECT "id","jellyfinServerId","url",COALESCE("jellyfinApiKey",'')
           FROM "Server"
           WHERE EXISTS(SELECT 1 FROM "Media" WHERE "serverId"="Server"."id")"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    let mut plan = LibraryRepairPlan::default();
    for server in servers {
        plan_server_repair(pool, server, &mut plan).await?;
    }
    Ok(plan)
}

async fn plan_server_repair(
    pool: &SqlitePool,
    (srv_id, jid, url, api_key): RepairServerRow,
    plan: &mut LibraryRepairPlan,
) -> Result<(), String> {
    if validate_safe_server_url(&url).is_err() {
        return Err(format!(
            "URL Jellyfin invalide pour le serveur {srv_id} ; aucune réparation effectuée"
        ));
    }
    let client = JellyfinClient::new(&url, &api_key).map_err(|_| {
        format!("Configurer la clé API Jellyfin du serveur {srv_id} avant la réparation")
    })?;
    let info = client.system_info().await.map_err(|_| {
        format!("Jellyfin inaccessible pour le serveur {srv_id} ; aucune réparation effectuée")
    })?;
    let identity_mismatch = check_server_identity(pool, &srv_id, &jid, &info.id).await?;
    let catalog = RemoteCatalog::load(&client, &srv_id).await?;

    let media_rows: Vec<RepairMediaRow> = sqlx::query_as(
        r#"SELECT "id","jellyfinMediaId","libraryName","resolution","title","type",COALESCE("providerIds",'{}')
           FROM "Media" WHERE "serverId"=?"#,
    )
    .bind(&srv_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    let provider_index = ProviderIndex::new(&catalog.items);
    let mut matched: usize = 0;
    for row in media_rows {
        let Some((library, resolution)) = catalog.locate(&row, &provider_index) else {
            plan.unresolved.push(catalog.diagnose(row, &srv_id));
            continue;
        };
        matched += 1;
        let (id, remote, before, before_resolution, ..) = row;
        if before.as_deref() != Some(library.as_str()) || !resolution.is_empty() {
            plan.changes.push(LibraryRepairChange {
                id,
                server: srv_id.clone(),
                remote,
                before,
                after: library,
                before_resolution,
                after_resolution: resolution,
            });
        }
    }

    if identity_mismatch {
        if matched == 0 {
            return Err(format!(
                "Identifiant importé provisoire pour le serveur {srv_id}, mais aucun média existant confirmé par Jellyfin ; aucune réparation effectuée"
            ));
        }
        if !is_legacy_server_alias(&jid) {
            plan.identities.push(LibraryRepairServerChange {
                id: srv_id,
                before: jid,
                after: info.id,
            });
        }
    }
    Ok(())
}

/// Compares the stored server identity with the one Jellyfin reports. Returns `true`
/// when a provisional identity must be replaced, and an error for any other mismatch.
async fn check_server_identity(
    pool: &SqlitePool,
    srv_id: &str,
    stored: &str,
    reported: &str,
) -> Result<bool, String> {
    if reported.trim().is_empty() {
        return Err(format!(
            "Jellyfin ne renvoie aucun identifiant pour le serveur {srv_id} ; aucune réparation effectuée"
        ));
    }
    if repair_remote_id(reported) == repair_remote_id(stored) {
        return Ok(false);
    }
    if !provisional_repair_identity(srv_id, stored) {
        return Err(format!(
            "Identité Jellyfin différente pour le serveur {srv_id} : enregistré dans la base = {stored:?} ; renvoyé par Jellyfin = {reported:?}. Vérifier l'identifiant importé et le serveur configuré. Aucune réparation effectuée."
        ));
    }

    let others: Vec<String> =
        sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id" <> ?"#)
            .bind(srv_id)
            .fetch_all(pool)
            .await
            .map_err(|e| e.to_string())?;
    if others
        .iter()
        .any(|other| repair_remote_id(other) == repair_remote_id(reported))
    {
        return Err(
            "Cet identifiant Jellyfin est déjà lié à un autre serveur ; aucune fusion automatique."
                .to_owned(),
        );
    }
    Ok(true)
}

/// Library membership and resolution of every item a server exposes.
#[derive(Default)]
struct RemoteCatalog {
    items: Vec<Item>,
    membership: HashMap<String, String>,
    resolutions: HashMap<String, String>,
    /// Items present in several libraries that carry different names.
    ambiguous: HashSet<String>,
}

impl RemoteCatalog {
    async fn load(client: &JellyfinClient, srv_id: &str) -> Result<Self, String> {
        let libraries = client.libraries().await.unwrap_or_default();
        if libraries.is_empty() {
            return Err(format!(
                "Bibliothèques Jellyfin indisponibles pour le serveur {srv_id} ; aucune réparation effectuée"
            ));
        }

        let mut catalog = Self::default();
        for lib in libraries {
            if lib.id.is_empty() || lib.name.trim().is_empty() {
                return Err(format!(
                    "Bibliothèque Jellyfin incomplète pour le serveur {srv_id}"
                ));
            }
            let items = client.library_items(&lib.id).await.map_err(|_| {
                format!("Lecture des bibliothèques Jellyfin échouée pour le serveur {srv_id} ; aucune réparation effectuée")
            })?;
            for item in items {
                let key = repair_remote_id(&item.id);
                if let Some(resolution) = item_resolution(&item) {
                    catalog
                        .resolutions
                        .insert(key.clone(), resolution.to_owned());
                }
                let previous = catalog.membership.insert(key.clone(), lib.name.clone());
                if previous.is_some_and(|name| name != lib.name) {
                    catalog.ambiguous.insert(key);
                }
                catalog.items.push(item);
            }
        }
        Ok(catalog)
    }

    /// Returns the library of a stored item, and its resolution when it was unknown
    /// and the item was found by its own ID.
    fn locate(&self, row: &RepairMediaRow, index: &ProviderIndex) -> Option<(String, String)> {
        let (_, remote, _, before_resolution, _, kind, raw_providers) = row;
        let key = repair_remote_id(remote);
        if self.ambiguous.contains(&key) {
            return None;
        }
        if let Some(library) = self.membership.get(&key) {
            let is_unknown =
                normalize_resolution(before_resolution.as_deref().unwrap_or("")) == "Unknown";
            let resolution = is_unknown
                .then(|| self.resolutions.get(&key).cloned())
                .flatten();
            return Some((library.clone(), resolution.unwrap_or_default()));
        }

        let ids = serde_json::from_str::<HashMap<String, String>>(raw_providers).ok()?;
        let recovered = repair_remote_id(&index.match_item(kind, &ids)?.id);
        if self.ambiguous.contains(&recovered) {
            return None;
        }
        Some((self.membership.get(&recovered)?.clone(), String::new()))
    }

    fn diagnose(&self, row: RepairMediaRow, srv_id: &str) -> LibraryRepairDiagnostic {
        let (media_id, remote_id, _, _, title, ..) = row;
        let key = repair_remote_id(&remote_id);
        let reason = if self.ambiguous.contains(&key) {
            "Présence dans plusieurs bibliothèques de noms différents"
        } else if key.starts_with("imported-media-") || key.is_empty() {
            "Identifiant Jellyfin manquant dans l’ancien import"
        } else {
            "Identifiant absent du catalogue Jellyfin accessible"
        };
        LibraryRepairDiagnostic {
            title,
            remote_id,
            server_id: srv_id.to_owned(),
            reason: reason.to_owned(),
            media_id,
        }
    }
}

pub(super) async fn apply_library_repair(
    pool: &SqlitePool,
    changes: &[LibraryRepairChange],
    identities: &[LibraryRepairServerChange],
) -> Result<usize, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    apply_server_identities(&mut tx, identities).await?;

    for c in changes {
        let res = sqlx::query(
            r#"UPDATE "Media"
               SET "libraryName"=?,
                   "resolution"=CASE WHEN ?<>'' THEN ? ELSE "resolution" END,
                   "updatedAt"=CURRENT_TIMESTAMP
               WHERE "id"=? AND "serverId"=? AND "jellyfinMediaId"=?
                 AND "libraryName" IS ?
                 AND (?='' OR "resolution" IS ?)"#,
        )
        .bind(&c.after)
        .bind(&c.after_resolution)
        .bind(&c.after_resolution)
        .bind(&c.id)
        .bind(&c.server)
        .bind(&c.remote)
        .bind(&c.before)
        .bind(&c.after_resolution)
        .bind(&c.before_resolution)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if res.rows_affected() != 1 {
            return Err(
                "Les données ont changé pendant la préparation. Relancer la tâche.".to_owned(),
            );
        }

        let actual: String = sqlx::query_scalar(
            r#"SELECT "libraryName" FROM "Media" WHERE "id"=? AND "serverId"=?"#,
        )
        .bind(&c.id)
        .bind(&c.server)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if actual != c.after {
            return Err("Vérification de la réparation échouée".to_owned());
        }

        if !c.after_resolution.is_empty() {
            let actual_res: String =
                sqlx::query_scalar(r#"SELECT "resolution" FROM "Media" WHERE "id"=?"#)
                    .bind(&c.id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            if actual_res != c.after_resolution {
                return Err("Vérification de résolution échouée".to_owned());
            }
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(changes.len())
}

async fn apply_server_identities(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    identities: &[LibraryRepairServerChange],
) -> Result<(), String> {
    for identity in identities {
        let rows: Vec<(String, String)> =
            sqlx::query_as(r#"SELECT "id","jellyfinServerId" FROM "Server""#)
                .fetch_all(&mut **tx)
                .await
                .map_err(|e| e.to_string())?;
        let conflict = rows.iter().any(|(id, jid)| {
            id != &identity.id && repair_remote_id(jid) == repair_remote_id(&identity.after)
        });
        if conflict {
            return Err(
                "Cet identifiant Jellyfin est déjà lié à un autre serveur ; aucune fusion automatique."
                    .to_owned(),
            );
        }

        let res = sqlx::query(
            r#"UPDATE "Server" SET "jellyfinServerId"=?, "updatedAt"=CURRENT_TIMESTAMP WHERE "id"=? AND "jellyfinServerId"=?"#,
        )
        .bind(&identity.after)
        .bind(&identity.id)
        .bind(&identity.before)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
        if res.rows_affected() != 1 {
            return Err(
                "Configuration du serveur modifiée pendant la préparation. Relancer la tâche."
                    .to_owned(),
            );
        }

        let actual: String =
            sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id"=?"#)
                .bind(&identity.id)
                .fetch_one(&mut **tx)
                .await
                .map_err(|e| e.to_string())?;
        if actual != identity.after {
            return Err("Vérification de l'identifiant du serveur échouée".to_owned());
        }
    }
    Ok(())
}
