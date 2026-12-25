//! Shared recursive CTE builders, filter clauses, and cross-server availability lookup.
//!
//! Mirrors Go's `recoveredMediaBase`, `recoveredMediaDetailBase`, `recoveredMediaFilters`,
//! and `mediaAvailability`.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use jellytrack_auth::{Principal, resolve_account};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_stats::history::zapping_clause;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::filters::get_server_scope;
use crate::library_access::library_access_clause;
use crate::responses::{excluded_libraries_clause, json_error};
use crate::routes::media_streams::sql_rows::{SqlArg, media_string, query_json_rows};
use crate::state::AppState;

/// SQL expression computing a media item's display resolution (inheriting from descendants).
pub const RECOVERED_RESOLUTION: &str = r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#;

/// SQL expression ranking display resolution (`5` = 4K down to `0` = unknown).
pub const RECOVERED_QUALITY_RANK: &str = concat!(
    r#"CASE WHEN LOWER(COALESCE("#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#",'')) LIKE '%4k%' OR COALESCE("#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#",'' ) LIKE '%2160%' THEN 5 WHEN COALESCE("#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#",'') LIKE '%1440%' THEN 4 WHEN COALESCE("#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#",'') LIKE '%1080%' THEN 3 WHEN COALESCE("#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#",'') LIKE '%720%' THEN 2 WHEN COALESCE("#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#",'')<>'' THEN 1 ELSE 0 END"#
);

/// Standard item `SELECT` projection joining `catalog` with aggregated playback totals.
pub const RECOVERED_ITEM_SELECT: &str = concat!(
    r#"SELECT m.*,COALESCE(a."plays",0) AS "plays",COALESCE(a."watchTimeMs",0) AS "watchTimeMs",a."lastPlayed",CASE WHEN a."plays">0 THEN 100.0*a."directPlays"/a."plays" ELSE NULL END AS "directPlayPercent","#,
    r#"COALESCE(NULLIF(m."resolution",''),(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))"#,
    r#" AS "displayResolution",(SELECT CASE WHEN SUM(c."durationMs")>0 THEN SUM(c."size")*8.0/SUM(c."durationMs") ELSE NULL END FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."type" IN ('Audio','Track') AND c."size">0 AND c."durationMs">0) AS "bitrateKbps" FROM catalog m LEFT JOIN agg a ON a."root"=m."id" "#
);

/// Builds the scoped recursive CTE prefix (`catalog`, `edges`, `family`, `valid`, `per_media`, `agg`).
pub async fn recovered_media_base<S: BuildHasher>(
    state: &AppState,
    principal: Option<&Principal>,
    headers: &HeaderMap,
    query: &HashMap<String, String, S>,
) -> Result<(String, Vec<SqlArg>), Response> {
    let driver = state.driver();
    let mut clauses = vec![
        excluded_libraries_clause(driver, "m"),
        r#"m."isAvailable"=1"#.to_owned(),
    ];
    let mut args: Vec<SqlArg> = Vec::new();

    let access = library_access_clause(state, principal, "m").await;
    clauses.push(access.clause);
    args.extend(access.args.into_iter().map(SqlArg::Text));

    let server_ids = get_server_scope(headers, query);
    if !server_ids.is_empty() {
        let marks = vec!["?"; server_ids.len()].join(",");
        clauses.push(format!(r#"m."serverId" IN ({marks})"#));
        args.extend(server_ids.into_iter().map(SqlArg::Text));
    }

    let mut playback = zapping_clause("p");
    let mut identity_cte = String::new();
    if let Some(p) = principal
        && !p.is_admin()
    {
        let account = resolve_account(&state.db, p)
            .await
            .map_err(|_| json_error(StatusCode::FORBIDDEN, "Identité utilisateur introuvable."))?;
        r#"playback_identity AS (SELECT CAST(? AS TEXT) AS "userId",CAST(? AS TEXT) AS "serverId"), "#
            .clone_into(&mut identity_cte);
        playback.push_str(
            r#" AND p."userId"=(SELECT "userId" FROM playback_identity) AND p."serverId"=(SELECT "serverId" FROM playback_identity)"#,
        );
        args.push(SqlArg::Text(account.id));
        args.push(SqlArg::Text(account.server_id));
    }

    let where_clauses = clauses.join(" AND ");
    let mut cte = format!(
        r#"WITH RECURSIVE catalog AS (SELECT m.*,s."name" AS "server",COALESCE((SELECT a."title" FROM "Media" a WHERE a."serverId"=m."serverId" AND a."id"=m."parentId" LIMIT 1),(SELECT a."title" FROM "Media" a WHERE a."serverId"=m."serverId" AND a."jellyfinMediaId"=m."parentId" LIMIT 1)) AS "parentTitle" FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE {where_clauses}), edges("parent","child") AS (SELECT p."id",c."id" FROM catalog p JOIN catalog c ON c."serverId"=p."serverId" AND c."parentId"=p."id" UNION SELECT p."id",c."id" FROM catalog p JOIN catalog c ON c."serverId"=p."serverId" AND c."parentId"=p."jellyfinMediaId"), family("root","member") AS (SELECT "id","id" FROM catalog UNION SELECT f."root",e."child" FROM family f JOIN edges e ON e."parent"=f."member"), {identity_cte}valid AS (SELECT p.* FROM "PlaybackHistory" p JOIN catalog m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {playback}), per_media AS (SELECT x."mediaId",x."plays",x."watchTimeMs",x."lastPlayed",x."directPlays" FROM (SELECT p."mediaId",p."serverId",COUNT(*) AS "plays",SUM(p."durationWatched")*1000 AS "watchTimeMs",MAX(p."startedAt") AS "lastPlayed",SUM(CASE WHEN p."playMethod"='DirectPlay' THEN 1 ELSE 0 END) AS "directPlays" FROM "PlaybackHistory" p WHERE {playback} GROUP BY p."mediaId",p."serverId") x JOIN catalog m ON m."id"=x."mediaId" AND m."serverId"=x."serverId"), agg AS (SELECT f."root",COALESCE(SUM(p."plays"),0) AS "plays",COALESCE(SUM(p."watchTimeMs"),0) AS "watchTimeMs",MAX(p."lastPlayed") AS "lastPlayed",COALESCE(SUM(p."directPlays"),0) AS "directPlays" FROM family f LEFT JOIN per_media p ON p."mediaId"=f."member" GROUP BY f."root") "#
    );

    if driver != DatabaseDriver::Postgres {
        cte = cte.replace(
            r#"FROM "PlaybackHistory" p JOIN catalog m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE "#,
            r#"FROM "PlaybackHistory" p WHERE p."mediaId" IN (SELECT "id" FROM catalog) AND p."serverId"=(SELECT m."serverId" FROM catalog m WHERE m."id"=p."mediaId") AND "#,
        );
    }

    Ok((cte, args))
}

/// Builds the connected-hierarchy CTE prefix for `GET /api/media/{id}`.
pub async fn recovered_media_detail_base<S: BuildHasher>(
    state: &AppState,
    principal: Option<&Principal>,
    headers: &HeaderMap,
    query: &HashMap<String, String, S>,
    id: &str,
) -> Result<(String, Vec<SqlArg>), Response> {
    let (mut base, base_args) = recovered_media_base(state, principal, headers, query).await?;
    let prefix = concat!(
        r#"WITH RECURSIVE links("parent","child") AS ("#,
        "\n",
        r#" SELECT p."id",c."id" FROM "Media" p JOIN "Media" c ON c."serverId"=p."serverId" AND c."parentId"=p."id""#,
        "\n",
        r#" UNION SELECT p."id",c."id" FROM "Media" p JOIN "Media" c ON c."serverId"=p."serverId" AND c."parentId"=p."jellyfinMediaId""#,
        "\n",
        r#" ), neighbors("source","target") AS (SELECT "parent","child" FROM links UNION SELECT "child","parent" FROM links), detail_scope("id") AS ("#,
        "\n",
        r#" SELECT "id" FROM "Media" WHERE "id"=? OR "jellyfinMediaId"=?"#,
        "\n",
        r#" UNION SELECT n."target" FROM detail_scope d JOIN neighbors n ON n."source"=d."id""#,
        "\n",
        r#" ), "#
    );
    base = base.replacen("WITH RECURSIVE ", prefix, 1);
    base = base.replace(r#"m."isAvailable"=1"#, "1=1");
    base = base.replacen(
        r#"FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE "#,
        r#"FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE m."id" IN (SELECT "id" FROM detail_scope) AND "#,
        1,
    );

    let mut args = Vec::with_capacity(base_args.len() + 2);
    args.push(SqlArg::Text(id.to_owned()));
    args.push(SqlArg::Text(id.to_owned()));
    args.extend(base_args);
    Ok((base, args))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryScopeParam {
    server_id: String,
    name: String,
}

/// Builds the `WHERE` predicate and bind arguments for `GET /api/media` filtering.
#[allow(clippy::too_many_lines)]
pub fn recovered_media_filters<S: BuildHasher>(
    driver: DatabaseDriver,
    query: &HashMap<String, String, S>,
) -> (String, Vec<SqlArg>) {
    let mut clauses = vec!["1=1".to_owned()];
    let mut args: Vec<SqlArg> = Vec::new();

    if query.get("groupSeries").map(String::as_str) == Some("true") {
        clauses.push(r#"m."type" NOT IN ('Season','Episode')"#.to_owned());
    }
    if query.get("groupAlbums").map(String::as_str) == Some("true") {
        clauses.push(r#"m."type" NOT IN ('Audio','Track','MusicTrack')"#.to_owned());
    }
    if let Some(raw) = query.get("libraryScopes").filter(|s| !s.is_empty()) {
        match serde_json::from_str::<Vec<LibraryScopeParam>>(raw) {
            Ok(scopes) if !scopes.is_empty() && scopes.len() <= 256 => {
                let mut parts = Vec::with_capacity(scopes.len());
                for scope in scopes {
                    parts.push(r#"(m."serverId"=? AND m."libraryName"=?)"#);
                    args.push(SqlArg::Text(scope.server_id));
                    args.push(SqlArg::Text(scope.name));
                }
                clauses.push(format!("({})", parts.join(" OR ")));
            }
            _ => clauses.push("1=0".to_owned()),
        }
    }
    if query.get("parents").map(String::as_str) == Some("true") {
        clauses.push(
            r#"m."type" IN ('Movie','Series','MusicAlbum') AND m."libraryName" IS NOT NULL AND m."libraryName"<>''"#
                .to_owned(),
        );
    }

    for (key, col) in [
        ("library", "libraryName"),
        ("artist", "artist"),
        ("type", "type"),
    ] {
        if let Some(val) = query.get(key).filter(|v| !v.is_empty()) {
            if key == "type" && (val == "music" || val == "Audio") {
                clauses.push(r#"m."type" IN ('MusicAlbum','Audio','Track')"#.to_owned());
            } else if key == "type" && val.eq_ignore_ascii_case("book") {
                clauses.push(r#"m."type" IN ('Book','AudioBook')"#.to_owned());
            } else {
                clauses.push(format!(r#"m."{col}"=?"#));
                args.push(SqlArg::Text(val.clone()));
            }
        }
    }

    if let Some(excluded) = query.get("excludeTypes").filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = excluded.split(',').collect();
        let marks = vec!["?"; parts.len()].join(",");
        clauses.push(format!(r#"m."type" NOT IN ({marks})"#));
        for part in parts {
            args.push(SqlArg::Text(part.to_owned()));
        }
    }

    if let Some(text) = query.get("q").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let mut parts = vec![
            r#"LOWER(m."title") LIKE LOWER(?)"#.to_owned(),
            r#"LOWER(m."artist") LIKE LOWER(?)"#.to_owned(),
        ];
        for column in ["directors", "actors", "studios"] {
            if driver == DatabaseDriver::Postgres {
                parts.push(format!(
                    r#"EXISTS (SELECT 1 FROM unnest(m."{column}") term WHERE LOWER(term) LIKE LOWER(?))"#
                ));
            } else {
                parts.push(format!(
                    r#"EXISTS (SELECT 1 FROM json_each(m."{column}") term WHERE LOWER(term.value) LIKE LOWER(?))"#
                ));
            }
        }
        clauses.push(format!("({})", parts.join(" OR ")));
        let pattern = format!("%{text}%");
        for _ in 0..5 {
            args.push(SqlArg::Text(pattern.clone()));
        }
    }

    if let Some(genre) = query.get("genre").filter(|s| !s.is_empty()) {
        if driver == DatabaseDriver::Postgres {
            clauses.push(
                r#"EXISTS (SELECT 1 FROM unnest(m."genres") genre WHERE LOWER(genre)=LOWER(?))"#
                    .to_owned(),
            );
        } else {
            clauses.push(
                r#"EXISTS (SELECT 1 FROM json_each(m."genres") genre WHERE LOWER(genre.value)=LOWER(?))"#
                    .to_owned(),
            );
        }
        args.push(SqlArg::Text(genre.clone()));
    }

    if let Some(resolution) = query.get("resolution").filter(|s| !s.is_empty()) {
        let known_rank = match resolution.as_str() {
            "4K" => Some(5_i64),
            "1440p" => Some(4),
            "1080p" => Some(3),
            "720p" => Some(2),
            "SD" => Some(1),
            _ => None,
        };
        if let Some(rank) = known_rank {
            clauses.push(format!("{RECOVERED_QUALITY_RANK}=?"));
            args.push(SqlArg::Int(rank));
        } else {
            clauses.push(
                r#"(LOWER(COALESCE(m."resolution",(SELECT c."resolution" FROM family f JOIN catalog c ON c."id"=f."member" WHERE f."root"=m."id" AND c."resolution" IS NOT NULL AND c."resolution"<>'' GROUP BY c."resolution" ORDER BY COUNT(*) DESC,c."resolution" LIMIT 1))) LIKE LOWER(?))"#.to_owned(),
            );
            args.push(SqlArg::Text(format!("%{resolution}%")));
        }
    }

    (clauses.join(" AND "), args)
}

/// Resolves all servers carrying the same work (matched by external provider IDs).
///
/// Mirrors Go's `Handler.mediaAvailability`.
pub async fn media_availability(
    state: &AppState,
    principal: Option<&Principal>,
    headers: &HeaderMap,
    item: &Map<String, Value>,
) -> Result<Vec<Value>, sqlx::Error> {
    let seed: HashMap<String, String> =
        serde_json::from_str(media_string(item.get("providerIds"))).unwrap_or_default();

    let mut all_query = HashMap::new();
    all_query.insert("servers".to_owned(), "all".to_owned());

    let Ok((base, mut args)) = recovered_media_base(state, principal, headers, &all_query).await
    else {
        return Ok(Vec::new());
    };
    args.push(SqlArg::Text(media_string(item.get("type")).to_owned()));

    let sql = format!(
        r#"{base}SELECT m."id",m."serverId",m."server",m."providerIds" FROM catalog m WHERE m."type"=?"#
    );
    let rows = query_json_rows(&state.db, &sql, &args).await?;

    let item_id = media_string(item.get("id"));
    let mut available = Vec::new();
    let mut seen_servers: HashSet<String> = HashSet::new();

    for row in rows {
        let mut matched = media_string(row.get("id")) == item_id;
        let ids: HashMap<String, String> =
            serde_json::from_str(media_string(row.get("providerIds"))).unwrap_or_default();
        for provider in [
            "Imdb",
            "Tmdb",
            "Tvdb",
            "MusicBrainzAlbum",
            "MusicBrainzTrack",
        ] {
            if let Some(seed_val) = seed.get(provider).filter(|v| !v.is_empty())
                && ids.get(provider).is_some_and(|v| v == seed_val)
            {
                matched = true;
            }
        }
        let srv_id = media_string(row.get("serverId")).to_owned();
        if matched && seen_servers.insert(srv_id) {
            available.push(json!({
                "serverId": row.get("serverId").cloned().unwrap_or(Value::Null),
                "name": row.get("server").cloned().unwrap_or(Value::Null),
                "mediaId": row.get("id").cloned().unwrap_or(Value::Null),
            }));
        }
    }

    Ok(available)
}
