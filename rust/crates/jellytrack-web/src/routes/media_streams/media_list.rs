//! Media listing, server options, and global search handlers.

use axum::Extension;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::Principal;
use jellytrack_db::{Database, contains_fold, contains_pattern, list_text};
use serde_json::{Map, Value, json};
use tracing::error;

use crate::filters::get_server_scope;
use crate::library_access::library_access_clause;
use crate::responses::{
    bounded_int, excluded_libraries_clause, first_non_empty, json_error, json_response, page,
    query_map,
};
use crate::routes::media_streams::media_base::{
    RECOVERED_ITEM_SELECT, RECOVERED_QUALITY_RANK, recovered_media_base, recovered_media_filters,
};
use crate::routes::media_streams::sql_rows::{
    SqlArg, media_string, query_json_rows, query_scalar_i64,
};
use crate::state::AppState;

/// `GET /api/media/server-options`
pub async fn media_server_options(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let sql = r#"SELECT "id","name","isActive" FROM "Server" WHERE "isActive"=TRUE OR NOT EXISTS(SELECT 1 FROM "Server" WHERE "isActive"=TRUE) ORDER BY "name","id""#;
    let Ok(options) = query_json_rows(&state.db, sql, &[]).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les serveurs.",
        );
    };
    json_response(
        StatusCode::OK,
        &json!({
            "servers": options,
            "selectedServers": get_server_scope(&headers, &query),
        }),
    )
}

/// `GET /api/media`
pub async fn media_list(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (base, mut args) =
        match recovered_media_base(&state, Some(&principal), &headers, &query).await {
            Ok(res) => res,
            Err(err_resp) => return err_resp,
        };

    let (where_clause, filters) = recovered_media_filters(state.driver(), &query);
    let base_arg_len = args.len();
    args.extend(filters.iter().cloned());

    let count_sql = format!("{base}SELECT COUNT(*) FROM catalog m WHERE {where_clause}");
    let (total_res, badges) = tokio::join!(
        query_scalar_i64(&state.db, &count_sql, &args),
        read_show_library_badges(&state.db),
    );
    let Ok(total) = total_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les médias.",
        );
    };

    let (limit, mut offset) = page(&query);
    if let Some(p) = query.get("page").filter(|s| !s.is_empty()) {
        offset = (bounded_int(Some(p.as_str()), 1, 1, 1_000_000) - 1) * limit;
    }
    if total > 0 && offset >= total {
        offset = ((total - 1) / limit) * limit;
    }
    if total == 0 {
        offset = 0;
    }

    let sort_by = first_non_empty(&[
        query.get("sortBy").map(String::as_str),
        query.get("sort").map(String::as_str),
    ]);
    let order = sort_order_sql(&sort_by);

    let resolution_unset = query.get("resolution").is_none_or(String::is_empty);
    let fast_path = resolution_unset
        && matches!(
            sort_by.as_str(),
            "added" | "new" | "recentlyAdded" | "title" | ""
        );

    let (item_base, mut item_args) = if fast_path {
        let mut optimized_base = base.replacen(
            r#"SELECT "id","id" FROM catalog UNION"#,
            &format!(
                r#"SELECT "id","id" FROM catalog WHERE "id" IN (SELECT m."id" FROM catalog m WHERE {where_clause} ORDER BY {order} LIMIT ? OFFSET ?) UNION"#
            ),
            1,
        );
        optimized_base = optimized_base.replacen(
            r#" GROUP BY p."mediaId"), agg AS"#,
            r#" AND p."mediaId" IN (SELECT "member" FROM family) GROUP BY p."mediaId"), agg AS"#,
            1,
        );

        let catalog_arg_count = if principal.is_admin() {
            base_arg_len
        } else {
            base_arg_len.saturating_sub(2)
        };
        let base_args = &args[..base_arg_len];
        let mut built = Vec::with_capacity(args.len() + filters.len() + 4);
        built.extend_from_slice(&base_args[..catalog_arg_count]);
        built.extend(filters.iter().cloned());
        built.push(SqlArg::Int(limit));
        built.push(SqlArg::Int(offset));
        built.extend_from_slice(&base_args[catalog_arg_count..]);
        built.extend(filters);
        (optimized_base, built)
    } else {
        (base, args)
    };

    item_args.push(SqlArg::Int(limit));
    item_args.push(SqlArg::Int(offset));
    let list_sql = format!(
        "{item_base}{RECOVERED_ITEM_SELECT}WHERE {where_clause} ORDER BY {order} LIMIT ? OFFSET ?"
    );
    let Ok(items) = query_json_rows(&state.db, &list_sql, &item_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les médias.",
        );
    };

    json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "total": total,
            "limit": limit,
            "offset": offset,
            "showLibraryMediaBadges": badges,
        }),
    )
}

fn sort_order_sql(sort_by: &str) -> String {
    match sort_by {
        "plays" | "popular" => r#"COALESCE(a."plays",0) DESC,m."title" ASC,m."id" ASC"#.to_owned(),
        "watchTime" | "time" | "watchtime" | "duration" => {
            r#"COALESCE(a."watchTimeMs",0) DESC,m."title" ASC,m."id" ASC"#.to_owned()
        }
        "quality" => {
            r#"CASE WHEN COALESCE(a."plays",0)>0 THEN 1.0*a."directPlays"/a."plays" ELSE 0 END DESC,m."title" ASC,m."id" ASC"#
                .to_owned()
        }
        "runtime" => r#"m."durationMs" DESC,m."title" ASC"#.to_owned(),
        "resolution" => format!(r#"{RECOVERED_QUALITY_RANK} DESC,m."title" ASC,m."id" ASC"#),
        "recent" => r#"a."lastPlayed" DESC,m."title" ASC"#.to_owned(),
        "added" | "new" | "recentlyAdded" => {
            r#"m."dateAdded" DESC,m."createdAt" DESC,m."id" DESC"#.to_owned()
        }
        _ => r#"m."title" ASC,m."id" ASC"#.to_owned(),
    }
}

async fn read_show_library_badges(db: &Database) -> bool {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };
    raw.flatten()
        .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
        .and_then(|cfg| cfg.get("showLibraryMediaBadges").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// `GET /api/search`
pub async fn search(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let q = query.get("q").map_or("", |s| s.trim());
    if q.len() < 2 {
        return json_response(StatusCode::OK, &json!({ "media": [], "users": [] }));
    }

    let driver = state.driver();
    let pattern = contains_pattern(q);
    let excluded = excluded_libraries_clause(driver, "m");
    let access = library_access_clause(&state, Some(&principal), "m").await;
    let title_like = contains_fold(driver, r#"m."title""#);
    let dir_like = contains_fold(driver, &list_text(driver, r#"m."directors""#));
    let actor_like = contains_fold(driver, &list_text(driver, r#"m."actors""#));

    let media_sql = format!(
        r#"SELECT m."id",m."jellyfinMediaId",m."title",m."type",m."libraryName",m."parentId",m."artist" FROM "Media" m WHERE m."isAvailable"=1 AND ({title_like} OR {dir_like} OR {actor_like}) AND {excluded} AND ({}) ORDER BY m."title" ASC LIMIT 10"#,
        access.clause
    );
    let mut media_args = Vec::with_capacity(3 + access.args.len());
    media_args.push(SqlArg::Text(pattern.clone()));
    media_args.push(SqlArg::Text(pattern.clone()));
    media_args.push(SqlArg::Text(pattern.clone()));
    media_args.extend(access.args.into_iter().map(SqlArg::Text));

    let user_sql = format!(
        r#"SELECT "id","jellyfinUserId","username" FROM "User" WHERE {} ORDER BY "username" ASC LIMIT 5"#,
        contains_fold(driver, r#""username""#)
    );
    let user_args = [SqlArg::Text(pattern)];

    let is_admin = principal.is_admin();
    let (media_res, user_res) =
        tokio::join!(query_json_rows(&state.db, &media_sql, &media_args), async {
            if is_admin {
                query_json_rows(&state.db, &user_sql, &user_args).await.ok()
            } else {
                None
            }
        });

    let media_rows = match media_res {
        Ok(rows) => rows,
        Err(err) => {
            error!(error = %err, "search media failed");
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Recherche impossible.");
        }
    };
    let media_list: Vec<Value> = media_rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.get("id").cloned().unwrap_or(Value::Null),
                "jellyfinMediaId": row.get("jellyfinMediaId").cloned().unwrap_or(Value::Null),
                "title": row.get("title").cloned().unwrap_or(Value::Null),
                "type": row.get("type").cloned().unwrap_or(Value::Null),
                "library": row.get("libraryName").cloned().unwrap_or(Value::Null),
                "parentId": row.get("parentId").cloned().unwrap_or(Value::Null),
                "subtitle": media_string(row.get("artist")),
            })
        })
        .collect();

    let user_list: Vec<Value> = user_res
        .unwrap_or_default()
        .into_iter()
        .map(|row| {
            json!({
                "id": row.get("id").cloned().unwrap_or(Value::Null),
                "jellyfinUserId": row.get("jellyfinUserId").cloned().unwrap_or(Value::Null),
                "username": row.get("username").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();

    json_response(
        StatusCode::OK,
        &json!({ "media": media_list, "users": user_list }),
    )
}
