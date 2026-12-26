//! Deep analytics, granular charts, network/transcoding analysis, and peak
//! demand predictions.
//!
//! Mirrors Go's `internal/stats/analytics.go`.

mod deep;
mod granular;
mod network;
mod types;

use std::collections::HashMap;

use crate::dashboard::DashboardNamedValue;

pub use deep::{credits_sql, get_detailed_deep_insights};
pub use granular::get_granular_analysis;
pub use network::{get_network_analysis, get_peak_predictions};
pub use types::{
    CategorizedItem, ClientStatItem, ClientTranscodePoint, CoupableMediaRow, DetailedDeepInsights,
    GenreStatItem, GranularAbandoned, GranularDropOff, GranularHourly, GranularResult,
    NetworkHourly, NetworkResult, NetworkStats, PeakPrediction,
};

pub(super) fn to_named_values<K: AsRef<str>>(
    map: &HashMap<K, i64>,
    limit: usize,
) -> Vec<DashboardNamedValue> {
    let mut list: Vec<DashboardNamedValue> = map
        .iter()
        .map(|(k, &v)| {
            #[allow(clippy::cast_precision_loss)]
            DashboardNamedValue {
                name: k.as_ref().to_owned(),
                value: v as f64,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        b.value
            .total_cmp(&a.value)
            .then_with(|| a.name.cmp(&b.name))
    });
    if limit > 0 {
        list.truncate(limit);
    }
    list
}

pub(super) fn truncate_title(title: &str, max_chars: usize) -> String {
    if title.chars().count() > max_chars {
        let mut out: String = title.chars().take(max_chars).collect();
        out.push('…');
        out
    } else {
        title.to_owned()
    }
}
