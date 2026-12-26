//! Incoming Jellyfin plugin event payloads, strict structural validation,
//! and flexible field extraction matching Go's `internal/plugin/payload.go`
//! and `jellyfin-plugin-JellyTrack`'s JSON contracts.

pub mod extract;
pub mod validate;

pub use extract::{
    array_value, bool_value, event_date, event_time, first_str, first_string, first_word,
    has_object_key, integer_value, json_text, non_negative_integer, normalized_ip, nullable_int,
    nullable_string, object_ref, object_value, parse_rate, position_label, string_array,
    string_value,
};
pub use validate::{
    MAX_COLLECTION_BATCH_SIZE, MAX_FIELD_NAME_LEN, MAX_JSON_DEPTH, MAX_OBJECT_FIELDS,
    MAX_STRING_LEN, SchemaVersion, schema_version, validate_json_value, validate_payload,
};
