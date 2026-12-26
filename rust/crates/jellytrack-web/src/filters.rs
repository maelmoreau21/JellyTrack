//! Request query & cookie filter parsing for dashboard and analytics routes.
//!
//! Mirrors Go's `internal/api/filters.go` and `getServerScope`.

use std::collections::HashMap;
use std::hash::BuildHasher;

use axum::http::HeaderMap;
use chrono::NaiveDate;
use jellytrack_auth::extract_cookie;
use jellytrack_stats::filter::DashboardFilter;

use crate::responses::{bounded_int, first_non_empty};

/// Name of the cookie storing the active multi-server scope selection.
pub const SERVER_SCOPE_COOKIE: &str = "jellytrack_server_scope";

/// Extracts the requested server scope from `servers`, `serverId`, or the `jellytrack_server_scope` cookie.
///
/// Returns an empty vector when all servers are selected (`""` or `"all"`).
pub fn get_server_scope<S: BuildHasher>(
    headers: &HeaderMap,
    query: &HashMap<String, String, S>,
) -> Vec<String> {
    let mut raw = query
        .get("servers")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            query
                .get("serverId")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();

    // The frontend writes the cookie with `encodeURIComponent` (`a%2Cb`).
    if raw.is_empty()
        && let Some(cookie_val) = extract_cookie(headers, SERVER_SCOPE_COOKIE)
        && let Some((decoded, _)) = url::form_urlencoded::parse(cookie_val.as_bytes()).next()
    {
        decoded.trim().clone_into(&mut raw);
    }

    if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
        return Vec::new();
    }

    split_filter_values(&raw)
}

/// Splits a comma-separated query parameter into trimmed non-empty values.
pub fn split_filter_values(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Builds a validated [`DashboardFilter`] from HTTP headers and query parameters.
///
/// Mirrors Go's `dashboardFilter(r, defaultDays)` error messages and defaults.
pub fn dashboard_filter<S: BuildHasher>(
    headers: &HeaderMap,
    query: &HashMap<String, String, S>,
    default_days: i32,
) -> Result<DashboardFilter, String> {
    let mut range_name = first_non_empty(&[
        query.get("timeRange").map(String::as_str),
        query.get("range").map(String::as_str),
    ]);
    let from = first_non_empty(&[
        query.get("from").map(String::as_str),
        query.get("startDate").map(String::as_str),
        query.get("dateFrom").map(String::as_str),
    ]);
    let to = first_non_empty(&[
        query.get("to").map(String::as_str),
        query.get("endDate").map(String::as_str),
        query.get("dateTo").map(String::as_str),
    ]);

    if !from.is_empty() || !to.is_empty() {
        let start = NaiveDate::parse_from_str(&from, "%Y-%m-%d")
            .map_err(|_| "Période personnalisée invalide.".to_owned())?;
        let end = NaiveDate::parse_from_str(&to, "%Y-%m-%d")
            .map_err(|_| "Période personnalisée invalide.".to_owned())?;
        if end < start {
            return Err("Période personnalisée invalide.".to_owned());
        }
        "custom".clone_into(&mut range_name);
    } else if range_name.eq_ignore_ascii_case("custom") {
        return Err("Dates de début et de fin requises.".to_owned());
    }

    let days_i64 = bounded_int(
        query.get("days").map(String::as_str),
        i64::from(default_days),
        1,
        3650,
    );
    let days = i32::try_from(days_i64).unwrap_or(default_days);

    Ok(DashboardFilter {
        time_range: range_name,
        days,
        from,
        to,
        media_type: query.get("type").cloned().unwrap_or_default(),
        server_ids: get_server_scope(headers, query),
        excluded_types: query
            .get("excludeTypes")
            .map_or_default(|s| split_filter_values(s)),
        excluded_libraries: query
            .get("excludeLibs")
            .map_or_default(|s| split_filter_values(s)),
    })
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;
    use axum::http::header::COOKIE;

    use super::*;

    #[test]
    fn server_scope_cookie_is_percent_decoded() {
        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE,
            HeaderValue::from_static("jellytrack_server_scope=a%2Cb"),
        );
        let no_query: HashMap<String, String> = HashMap::new();
        assert_eq!(get_server_scope(&headers, &no_query), ["a", "b"]);

        headers.insert(
            COOKIE,
            HeaderValue::from_static("jellytrack_server_scope=all"),
        );
        assert_eq!(get_server_scope(&headers, &no_query), Vec::<String>::new());
    }
}
