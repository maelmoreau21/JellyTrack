//! Playback history listing (`GET /api/history`), export (`GET /api/logs/export`),
//! chart drilldown filters, telemetry enrichment, and anomaly alerts.
//!
//! Mirrors Go's `internal/api/history_handlers.go`, `history_recovery.go`,
//! `history_chart_filters.go`, and `history_export.go`.

mod alerts;
mod export;
mod query;
mod rows;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::{AdminPrincipal, AuthenticatedPrincipal, Principal};
use jellytrack_stats::SqlParam;
use serde_json::{Map, Value};

use crate::enrichment::{
    enrich_audio_bitrates, enrich_history, map_str, mark_profile_reconnections,
};
use crate::multiserver::server_names;
use crate::responses::{json_response, query_map, server_error};
use crate::state::AppState;

pub use query::{history_library_category, history_track_filter};

use alerts::{apply_history_alerts, collect_alert_targets, load_alert_data};
use export::write_history_export;
use query::build_history_query;
use rows::{fetch_history_page, query_hist_count};

/// `GET /api/history` (user-protected).
pub async fn history_handler(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    serve_history(&state, &principal, &headers, &uri, false).await
}

/// `GET /api/logs/export` (admin-protected).
pub async fn history_export_handler(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    serve_history(&state, &principal, &headers, &uri, true).await
}

const HISTORY_COLUMNS: &str = r#"p."id",CAST(p."startedAt" AS TEXT),CAST(p."endedAt" AS TEXT),CAST(p."durationWatched" AS BIGINT),COALESCE(p."playMethod",''),u."username",m."title",m."type",m."libraryName",m."id",COALESCE(u."id",''),m."jellyfinMediaId",p."serverId",p."clientName",p."deviceName",p."ipAddress",p."country",p."city",p."audioCodec",p."audioLanguage",p."subtitleCodec",p."subtitleLanguage",CAST(p."bitrate" AS BIGINT),p."pauseCount",p."audioChanges",p."subtitleChanges",p."seekCount",p."rewatchCount",p."speedChangeCount",p."eventSource",m."resolution",COALESCE(m."durationMs",0),m."parentId",m."artist",EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."serverId"=p."serverId" AND a."userId"=p."userId" AND a."mediaId"=p."mediaId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND p."endedAt" IS NULL)))"#;

async fn serve_history(
    state: &AppState,
    principal: &Principal,
    headers: &HeaderMap,
    uri: &Uri,
    export: bool,
) -> Response {
    let query = query_map(uri);
    let parts = match build_history_query(state, principal, headers, &query, export).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let where_sql = parts.clauses.join(" AND ");
    let base = format!(
        r#" FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {where_sql}"#
    );
    let count_base = if parts.needs_user_join_for_count {
        base.clone()
    } else {
        format!(
            r#" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {where_sql}"#
        )
    };

    let count_sql = state.db.bind(format!("SELECT COUNT(*){count_base}"));

    let mut page_params = parts.params.clone();
    let page_clause = if export {
        String::new()
    } else {
        page_params.push(SqlParam::Int(parts.limit));
        page_params.push(SqlParam::Int(parts.offset));
        " LIMIT ? OFFSET ?".to_owned()
    };

    let select_sql = state.db.bind(format!(
        "SELECT {HISTORY_COLUMNS}{base} ORDER BY {order}{page_clause}",
        order = parts.order_clause,
    ));

    let (count_res, page_res, names_res) = tokio::join!(
        query_hist_count(&state.db, &count_sql, &parts.params),
        fetch_history_page(&state.db, &select_sql, &page_params),
        server_names(&state.db),
    );
    let Ok(total) = count_res else {
        return server_error("Impossible de charger l’historique.");
    };
    let Ok(mut out) = page_res else {
        return server_error("Impossible de charger l’historique.");
    };
    let Ok(names) = names_res else {
        return server_error("Cannot read servers");
    };

    for row in &mut out {
        let sname = names
            .get(map_str(row, "serverId"))
            .cloned()
            .unwrap_or_default();
        row.insert("serverName".to_owned(), Value::String(sname));
    }

    mark_profile_reconnections(&mut out);

    if export {
        if enrich_audio_bitrates(&state.db, &mut out).await.is_err() {
            return server_error("Impossible de charger la chronologie.");
        }
        return write_history_export(&state.db, &query, &out).await;
    }

    let mut response = Map::new();
    response.insert("total".to_owned(), Value::Number(total.into()));
    response.insert("limit".to_owned(), Value::Number(parts.limit.into()));
    response.insert("offset".to_owned(), Value::Number(parts.offset.into()));
    response.insert("periodDays".to_owned(), Value::Number(parts.days.into()));

    if principal.is_admin() {
        let (users, ips) = collect_alert_targets(&out);
        let (enrich_res, alerts_res) = tokio::join!(
            enrich_history(&state.db, &parts.access, &mut out),
            load_alert_data(&state.db, &users, &ips),
        );
        if enrich_res.is_err() {
            return server_error("Impossible de charger la chronologie.");
        }
        let Ok(alert_data) = alerts_res else {
            return server_error("Impossible de charger les alertes.");
        };
        let (alerts, hot_ips) = apply_history_alerts(&mut out, alert_data);
        response.insert("newCountryAlerts".to_owned(), Value::Number(alerts.into()));
        response.insert("topHotIps".to_owned(), Value::Array(hot_ips));
    } else if enrich_history(&state.db, &parts.access, &mut out)
        .await
        .is_err()
    {
        return server_error("Impossible de charger la chronologie.");
    }

    response.insert(
        "items".to_owned(),
        Value::Array(out.into_iter().map(Value::Object).collect()),
    );
    json_response(StatusCode::OK, &Value::Object(response))
}
