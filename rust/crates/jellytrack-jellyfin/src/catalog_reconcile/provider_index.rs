//! External provider ID indexing (`tmdb`, `imdb`, `tvdb`) for unambiguous replacement matching.

use std::collections::HashMap;
use std::hash::BuildHasher;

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
pub struct ProviderIndex<'a> {
    candidates: HashMap<String, Vec<&'a Item>>,
}

impl<'a> ProviderIndex<'a> {
    /// Indexes Jellyfin catalog items without copying them.
    pub fn new(items: impl IntoIterator<Item = &'a Item>) -> Self {
        let mut candidates: HashMap<String, Vec<&'a Item>> = HashMap::new();
        for item in items {
            for key in provider_keys(&item.item_type, &item.provider_ids) {
                candidates.entry(key).or_default().push(item);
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
    ) -> Option<&'a Item> {
        let mut matched: Option<&'a Item> = None;
        for key in provider_keys(kind, ids) {
            let Some(found) = self.candidates.get(&key) else {
                continue;
            };
            if found.len() > 1 {
                return None;
            }
            if let Some(&candidate) = found.first() {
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
