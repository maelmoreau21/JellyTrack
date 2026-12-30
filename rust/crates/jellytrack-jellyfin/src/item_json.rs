//! Custom JSON deserialization for Jellyfin [`Item`] payloads.
//!
//! Jellyfin sends credits inside `People` (`{Name, Type}`) and studios as `NameGuidPair` objects (`{Name, Id}`),
//! while older/imported catalogs may supply plain string arrays for `Directors`,
//! `Actors`, and `Studios`.

use std::collections::HashMap;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

/// Reads an explicit `null` like an absent field: a single one must not make a whole
/// page of users or items unreadable.
pub(crate) fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// Video/audio/subtitle stream metadata nested under [`MediaSource`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaStream {
    /// Stream type (e.g. `"Video"`, `"Audio"`, `"Subtitle"`).
    #[serde(rename = "Type", default, deserialize_with = "null_default")]
    pub stream_type: String,
    /// Video width in pixels.
    #[serde(rename = "Width", default, deserialize_with = "null_default")]
    pub width: i32,
    /// Video height in pixels.
    #[serde(rename = "Height", default, deserialize_with = "null_default")]
    pub height: i32,
}

/// Media source container reported by Jellyfin.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaSource {
    /// File size in bytes.
    #[serde(rename = "Size", default, deserialize_with = "null_default")]
    pub size: i64,
    /// Streams belonging to this media source.
    #[serde(rename = "MediaStreams", default, deserialize_with = "null_default")]
    pub media_streams: Vec<MediaStream>,
}

/// A catalog item returned by Jellyfin's `/Items` or `/Sessions` endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Item {
    /// External provider identifiers (e.g. `Tmdb`, `Imdb`, `Tvdb`).
    #[serde(rename = "ProviderIds")]
    pub provider_ids: HashMap<String, String>,
    /// Jellyfin item identifier.
    #[serde(rename = "Id")]
    pub id: String,
    /// Display title.
    #[serde(rename = "Name")]
    pub name: String,
    /// Item kind (`Movie`, `Series`, `Episode`, `Audio`, etc.).
    #[serde(rename = "Type")]
    pub item_type: String,
    /// Immediate parent item ID.
    #[serde(rename = "ParentId")]
    pub parent_id: String,
    /// Parent series ID for episodes/seasons.
    #[serde(rename = "SeriesId")]
    pub series_id: String,
    /// Parent season ID for episodes.
    #[serde(rename = "SeasonId")]
    pub season_id: String,
    /// Parent album ID for tracks.
    #[serde(rename = "AlbumId")]
    pub album_id: String,
    /// Genre names.
    #[serde(rename = "Genres")]
    pub genres: Vec<String>,
    /// Director names (merged from `Directors` and `People` with `Type = "Director"`).
    #[serde(rename = "Directors")]
    pub directors: Vec<String>,
    /// Actor names (merged from `Actors` and `People` with `Type = "Actor" | "GuestStar"`).
    #[serde(rename = "Actors")]
    pub actors: Vec<String>,
    /// Studio names (decoded from either `{"Name": "..."}` objects or plain strings).
    #[serde(rename = "Studios")]
    pub studios: Vec<String>,
    /// Runtime in Jellyfin ticks (10,000 ticks = 1 ms).
    #[serde(rename = "RunTimeTicks")]
    pub runtime_ticks: i64,
    /// ISO 8601 creation timestamp string.
    #[serde(rename = "DateCreated")]
    pub date_created: String,
    /// Album artist name for audio items.
    #[serde(rename = "AlbumArtist")]
    pub album_artist: String,
    /// Media sources and stream info.
    #[serde(rename = "MediaSources")]
    pub media_sources: Vec<MediaSource>,
}

#[derive(Deserialize)]
struct WirePerson {
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    name: String,
    #[serde(rename = "Type", default, deserialize_with = "null_default")]
    person_type: String,
}

#[derive(Deserialize)]
struct WireStudioObj {
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    name: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireStudio {
    Name(String),
    Object(WireStudioObj),
}

#[derive(Deserialize)]
struct WireItem {
    #[serde(rename = "ProviderIds", default)]
    provider_ids: Option<HashMap<String, Option<String>>>,
    #[serde(rename = "Id", default)]
    id: Option<String>,
    #[serde(rename = "Name", default)]
    name: Option<String>,
    #[serde(rename = "Type", default)]
    item_type: Option<String>,
    #[serde(rename = "ParentId", default)]
    parent_id: Option<String>,
    #[serde(rename = "SeriesId", default)]
    series_id: Option<String>,
    #[serde(rename = "SeasonId", default)]
    season_id: Option<String>,
    #[serde(rename = "AlbumId", default)]
    album_id: Option<String>,
    #[serde(rename = "Genres", default)]
    genres: Option<Vec<String>>,
    #[serde(rename = "Directors", default)]
    directors: Option<Vec<String>>,
    #[serde(rename = "Actors", default)]
    actors: Option<Vec<String>>,
    #[serde(rename = "Studios", default)]
    studios: Option<Vec<serde_json::Value>>,
    #[serde(rename = "People", default)]
    people: Option<Vec<WirePerson>>,
    #[serde(rename = "RunTimeTicks", default)]
    runtime_ticks: Option<i64>,
    #[serde(rename = "DateCreated", default)]
    date_created: Option<String>,
    #[serde(rename = "AlbumArtist", default)]
    album_artist: Option<String>,
    #[serde(rename = "MediaSources", default)]
    media_sources: Option<Vec<MediaSource>>,
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = WireItem::deserialize(deserializer)?;

        let mut directors = wire.directors.unwrap_or_default();
        let mut actors = wire.actors.unwrap_or_default();

        if let Some(people) = wire.people {
            for person in people {
                match person.person_type.to_ascii_lowercase().as_str() {
                    "director" => append_unique_name(&mut directors, &person.name),
                    "actor" | "gueststar" => append_unique_name(&mut actors, &person.name),
                    _ => {}
                }
            }
        }

        let mut studios = Vec::new();
        if let Some(raw_studios) = wire.studios {
            for raw in raw_studios {
                let parsed: WireStudio = serde_json::from_value(raw).map_err(de::Error::custom)?;
                let name = match parsed {
                    WireStudio::Name(s) => s,
                    WireStudio::Object(obj) => obj.name,
                };
                append_unique_name(&mut studios, &name);
            }
        }

        Ok(Self {
            provider_ids: wire
                .provider_ids
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(provider, id)| Some((provider, id?)))
                .collect(),
            id: wire.id.unwrap_or_default(),
            name: wire.name.unwrap_or_default(),
            item_type: wire.item_type.unwrap_or_default(),
            parent_id: wire.parent_id.unwrap_or_default(),
            series_id: wire.series_id.unwrap_or_default(),
            season_id: wire.season_id.unwrap_or_default(),
            album_id: wire.album_id.unwrap_or_default(),
            genres: wire.genres.unwrap_or_default(),
            directors,
            actors,
            studios,
            runtime_ticks: wire.runtime_ticks.unwrap_or_default(),
            date_created: wire.date_created.unwrap_or_default(),
            album_artist: wire.album_artist.unwrap_or_default(),
            media_sources: wire.media_sources.unwrap_or_default(),
        })
    }
}

fn append_unique_name(list: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    if !list.iter().any(|existing| existing == trimmed) {
        list.push(trimmed.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Page {
        #[serde(rename = "Items", default)]
        items: Vec<Item>,
    }

    #[test]
    fn studios_accept_objects_and_legacy_strings() {
        for data in [
            r#"{"Items":[{"Id":"m","Studios":[{"Name":"Studio","Id":"123"},"Legacy"]}]}"#,
            r#"{"Items":[{"Id":"m","Studios":["Studio","Legacy"]}]}"#,
        ] {
            let page: Page = serde_json::from_str(data).unwrap();
            assert_eq!(page.items.len(), 1);
            assert_eq!(page.items[0].studios, vec!["Studio", "Legacy"]);
        }

        let malformed = serde_json::from_str::<Page>(r#"{"Items":[{"Studios":[123]}]}"#);
        assert!(malformed.is_err(), "malformed studio should be rejected");
    }

    #[test]
    fn null_fields_read_like_absent_ones() {
        let page: Page = serde_json::from_str(
            r#"{"Items":[{"Id":"m","Name":null,"ProviderIds":{"Tmdb":null,"Imdb":"tt1"},"People":[{"Name":null,"Type":null}],"Studios":[{"Name":null}],"MediaSources":[{"Size":null,"MediaStreams":null},{"MediaStreams":[{"Type":null,"Width":null,"Height":null}]}]}]}"#,
        )
        .unwrap();
        assert_eq!(
            page.items[0].provider_ids,
            HashMap::from([("Imdb".to_owned(), "tt1".to_owned())])
        );

        let users: Vec<crate::User> =
            serde_json::from_str(r#"[{"Id":"u","Name":"Alice","LastActivityDate":null,"Policy":{"EnabledFolders":null}}]"#)
                .unwrap();
        assert_eq!(users[0].name, "Alice");
        let sessions: Vec<crate::Session> = serde_json::from_str(
            r#"[{"Id":"s","UserId":null,"PlayState":null,"NowPlayingItem":null}]"#,
        )
        .unwrap();
        assert_eq!(sessions[0].id, "s");
    }

    #[test]
    fn decodes_jellyfin_people_credits_and_legacy_arrays() {
        let item: Item = serde_json::from_str(
            r#"{"Id":"film","Name":"Film","People":[{"Name":"Director","Type":"Director"},{"Name":"Actor","Type":"Actor"},{"Name":"Actor","Type":"GuestStar"},{"Name":"Writer","Type":"Writer"}],"Studios":[{"Id":"studio","Name":"Studio"}],"MediaSources":[{"Size":42}]}"#,
        )
        .unwrap();
        assert_eq!(item.id, "film");
        assert_eq!(item.directors, vec!["Director"]);
        assert_eq!(item.actors, vec!["Actor"]);
        assert_eq!(item.studios, vec!["Studio"]);
        assert_eq!(item.media_sources[0].size, 42);

        let legacy: Item = serde_json::from_str(
            r#"{"Directors":["Legacy"],"Actors":["Actor"],"Studios":["Studio"]}"#,
        )
        .unwrap();
        assert_eq!(legacy.directors, vec!["Legacy"]);
        assert_eq!(legacy.actors, vec!["Actor"]);
        assert_eq!(legacy.studios, vec!["Studio"]);
    }
}
