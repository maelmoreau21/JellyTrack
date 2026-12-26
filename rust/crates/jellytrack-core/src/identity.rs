//! Media server identifier normalization.
//!
//! The same remote object may be spelled as a compact (32 hexadecimal digits) or
//! dashed UUID, in either case. Any other identifier is opaque: it stays
//! case-sensitive and its punctuation is never stripped.

/// Returns the lowercase compact spelling of `value` when it is a compact or
/// dashed (`8-4-4-4-12`) UUID, and `None` when it is an opaque identifier.
pub fn compact_uuid(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let dashed = match bytes.len() {
        32 => false,
        36 => true,
        _ => return None,
    };
    let is_uuid = bytes.iter().enumerate().all(|(index, byte)| {
        if dashed && matches!(index, 8 | 13 | 18 | 23) {
            *byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    });
    is_uuid.then(|| value.replace('-', "").to_ascii_lowercase())
}

/// Returns the canonical spelling of an identifier: lowercase dashed for UUIDs,
/// trimmed but otherwise unchanged for opaque identifiers.
pub fn normalize_id(raw: &str) -> String {
    let value = raw.trim();
    compact_uuid(value).map_or_else(|| value.to_owned(), |compact| dash(&compact))
}

/// Returns every spelling to look up: `[compact, dashed]` for UUIDs, `[value]`
/// for opaque identifiers. The first form is a stable comparison key.
pub fn jellyfin_id_forms(value: &str) -> Vec<String> {
    match compact_uuid(value) {
        Some(compact) => {
            let dashed = dash(&compact);
            vec![compact, dashed]
        }
        None => vec![value.to_owned()],
    }
}

/// Reports whether two non-empty identifiers name the same remote object.
pub fn same_jellyfin_id(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || compact_uuid(a).is_some_and(|key| compact_uuid(b).as_ref() == Some(&key))
}

fn dash(compact: &str) -> String {
    format!(
        "{}-{}-{}-{}-{}",
        &compact[..8],
        &compact[8..12],
        &compact[12..16],
        &compact[16..20],
        &compact[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPACT: &str = "aabbccddeeff00112233445566778899";
    const DASHED: &str = "aabbccdd-eeff-0011-2233-445566778899";

    #[test]
    fn uuid_spellings_are_equivalent() {
        for spelling in [COMPACT, DASHED, &COMPACT.to_uppercase()] {
            assert_eq!(compact_uuid(spelling).as_deref(), Some(COMPACT));
            assert_eq!(normalize_id(spelling), DASHED);
            assert_eq!(jellyfin_id_forms(spelling), [COMPACT, DASHED]);
            assert!(same_jellyfin_id(spelling, DASHED));
        }
    }

    #[test]
    fn opaque_ids_keep_case_and_punctuation() {
        for opaque in [
            "Server-A",
            "aabbccddeeff0011223344556677889-9",
            "é".repeat(16).as_str(),
        ] {
            assert_eq!(compact_uuid(opaque), None);
            assert_eq!(jellyfin_id_forms(opaque), [opaque]);
        }
        assert_eq!(normalize_id(" Server-A "), "Server-A");
        assert!(same_jellyfin_id("Server-A", "Server-A"));
        assert!(!same_jellyfin_id("Server-A", "server-a"));
        assert!(!same_jellyfin_id("Server-A", "ServerA"));
        assert!(!same_jellyfin_id("", ""));
    }
}
