//! Catalogue-scoped deep credit statistics (`?catalogue=true` on `/api/stats/deep`).
//!
//! Mirrors Go's `internal/api/catalogue_deep_parity.go`: ranks directors, actors,
//! and studios by distinct `Movie`/`Series` catalog titles rather than watched sessions.

use std::collections::HashMap;
use std::hash::BuildHasher;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Serialize;
use serde_json::json;

use crate::filters::get_server_scope;
use crate::responses::{excluded_libraries_clause, json_error, json_response};
use crate::routes::media_streams::sql_rows::{SqlArg, media_string_list, query_json_rows};
use crate::state::AppState;

#[derive(Debug, Serialize)]
struct CatalogueCreditCount {
    name: String,
    count: usize,
}

/// Computes top-10 directors, actors, and studios counted by distinct catalog titles.
///
/// Exposed for `routes::analytics_history`'s `/api/stats/deep` admin endpoint.
pub async fn catalogue_deep_stats<S: BuildHasher>(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String, S>,
) -> Response {
    let mut clauses = vec![
        r#"m."type" IN ('Movie','Series')"#.to_owned(),
        excluded_libraries_clause(state.driver(), "m"),
    ];
    let mut args: Vec<SqlArg> = Vec::new();
    let servers = get_server_scope(headers, query);
    if !servers.is_empty() {
        let marks = vec!["?"; servers.len()].join(",");
        clauses.push(format!(r#"m."serverId" IN ({marks})"#));
        args.extend(servers.into_iter().map(SqlArg::Text));
    }

    let sql = format!(
        r#"SELECT m."directors",m."actors",m."studios" FROM "Media" m WHERE {}"#,
        clauses.join(" AND ")
    );
    let Ok(rows) = query_json_rows(&state.db, &sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les classements du catalogue.",
        );
    };

    let mut directors: HashMap<String, usize> = HashMap::new();
    let mut actors: HashMap<String, usize> = HashMap::new();
    let mut studios: HashMap<String, usize> = HashMap::new();

    for row in &rows {
        count_names(row.get("directors"), &mut directors);
        count_names(row.get("actors"), &mut actors);
        count_names(row.get("studios"), &mut studios);
    }

    json_response(
        StatusCode::OK,
        &json!({
            "topDirectors": rank_top_ten(directors),
            "topActors": rank_top_ten(actors),
            "topStudios": rank_top_ten(studios),
        }),
    )
}

fn count_names(val: Option<&serde_json::Value>, counts: &mut HashMap<String, usize>) {
    for name in media_string_list(val) {
        if !name.trim().is_empty() {
            *counts.entry(name).or_insert(0) += 1;
        }
    }
}

fn rank_top_ten(counts: HashMap<String, usize>) -> Vec<CatalogueCreditCount> {
    let mut items: Vec<CatalogueCreditCount> = counts
        .into_iter()
        .map(|(name, count)| CatalogueCreditCount { name, count })
        .collect();
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    items.truncate(10);
    items
}
