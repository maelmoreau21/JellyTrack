//! Deep playback insights: categorized top media, genres, clients, devices,
//! audio/subtitle codecs, and inherited credits.

use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::media::excluded_libraries_clause;
use jellytrack_db::{Database, list_text};
use sqlx::Row;

use crate::client_ecosystem::{ApplicationPoint, application_point};
use crate::dashboard::normalize_resolution;
use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone,
};
use crate::history::zapping_clause;
use crate::parity::{
    bump, invalid_telemetry_token, normalize_language_tag, round_decimals, visual_telemetry,
};
use crate::stats::{CreditStatItem, parse_list};

use super::to_named_values;
use super::types::{CategorizedItem, ClientStatItem, DetailedDeepInsights, GenreStatItem};

/// Selects the credits of a playback as JSON text. An episode without its own
/// credits inherits from its season, then from its series.
pub fn credits_sql(driver: DatabaseDriver, column: &str) -> String {
    let list = |table: &str| {
        format!(
            r"NULLIF({},'[]')",
            list_text(driver, &format!(r#"{table}."{column}""#))
        )
    };
    format!(
        r#"COALESCE({m},CASE WHEN m."type"='Episode' THEN COALESCE(CASE WHEN parent."type" IN ('Season','Series') THEN {parent} END,CASE WHEN grandparent."type"='Series' THEN {grand} END) END,'[]')"#,
        m = list("m"),
        parent = list("parent"),
        grand = list("grandparent"),
    )
}

struct DeepRow {
    method: String,
    client: String,
    device: String,
    audio: String,
    sub: String,
    duration_watched: i64,
    title: String,
    media_type: String,
    resolution: String,
    genres: String,
    directors: String,
    actors: String,
    studios: String,
    audio_codec: String,
    sub_codec: String,
    parent_title: String,
    parent_type: String,
    grand_title: String,
    grand_type: String,
}

/// Computes comprehensive deep analytics for top media, genres, clients,
/// devices, ecosystems, audio/subtitle codecs, and credits.
pub async fn get_detailed_deep_insights(
    db: &Database,
    filter: &DashboardFilter,
) -> StatsResult<DetailedDeepInsights> {
    let driver = db.driver();
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let mut cond = analytics_conditions(filter, now)?;
    let excluded = excluded_libraries_clause(driver, "m");
    if !excluded.is_empty() {
        cond.clauses.push(excluded);
    }
    cond.clauses.push(zapping_clause("p"));

    let raw_sql = format!(
        r#"
        SELECT p."playMethod", COALESCE(p."clientName", '?'), COALESCE(p."deviceName", '?'),
               COALESCE(p."audioLanguage", ''), COALESCE(p."subtitleLanguage", ''),
               CAST(p."durationWatched" AS BIGINT),
               COALESCE(m."title", 'Unknown'), COALESCE(m."type", 'Unknown'),
               COALESCE(m."resolution", 'Unknown'), {genres_sql},
               {dir_sql}, {act_sql}, {stu_sql},
               COALESCE(p."audioCodec",''), COALESCE(p."subtitleCodec",''),
               COALESCE(parent."title",''), COALESCE(parent."type",''),
               COALESCE(grandparent."title",''), COALESCE(grandparent."type",'')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId"
        LEFT JOIN "Media" parent ON parent."id"=COALESCE((SELECT "id" FROM "Media" WHERE "serverId"=m."serverId" AND "id"=m."parentId"),(SELECT "id" FROM "Media" WHERE "serverId"=m."serverId" AND "jellyfinMediaId"=m."parentId"))
        LEFT JOIN "Media" grandparent ON grandparent."id"=COALESCE((SELECT "id" FROM "Media" WHERE "serverId"=parent."serverId" AND "id"=parent."parentId"),(SELECT "id" FROM "Media" WHERE "serverId"=parent."serverId" AND "jellyfinMediaId"=parent."parentId"))
        WHERE {where_sql}
        "#,
        genres_sql = list_text(driver, r#"m."genres""#),
        dir_sql = credits_sql(driver, "directors"),
        act_sql = credits_sql(driver, "actors"),
        stu_sql = credits_sql(driver, "studios"),
        where_sql = cond.clauses.join(" AND "),
    );
    let sql = db.bind(&raw_sql);
    let rows = fetch_deep_rows(db, &sql, &cond.params).await?;

    Ok(aggregate_deep_rows(&rows))
}

#[derive(Default)]
struct DeepAccumulator {
    cat_movie: HashMap<String, CategorizedItem>,
    cat_series: HashMap<String, CategorizedItem>,
    cat_album: HashMap<String, CategorizedItem>,
    cat_book: HashMap<String, CategorizedItem>,
    genres_map: HashMap<String, GenreStatItem>,
    client_map: HashMap<String, i64>,
    method_map: HashMap<&'static str, i64>,
    res_map: HashMap<String, i64>,
    device_map: HashMap<String, i64>,
    application_map: HashMap<String, ApplicationPoint>,
    audio_map: HashMap<String, i64>,
    sub_map: HashMap<String, i64>,
    dir_map: HashMap<String, i64>,
    act_map: HashMap<String, i64>,
    stu_map: HashMap<String, i64>,
}

fn record_deep_row(acc: &mut DeepAccumulator, row: &DeepRow) {
    #[allow(clippy::cast_precision_loss)]
    let dur_h = row.duration_watched as f64 / 3600.0;
    let m_type_lower = row.media_type.to_ascii_lowercase();

    let (target_cat, cat_type) =
        if m_type_lower.contains("series") || m_type_lower.contains("episode") {
            (&mut acc.cat_series, "Series")
        } else if m_type_lower.contains("audio")
            || m_type_lower.contains("track")
            || m_type_lower.contains("album")
        {
            (&mut acc.cat_album, "Music")
        } else if m_type_lower.contains("book") {
            (&mut acc.cat_book, "Book")
        } else {
            (&mut acc.cat_movie, "Movie")
        };

    let category_title: &str = if row.media_type == "Episode" {
        if row.parent_type == "Season" && row.grand_type == "Series" {
            &row.grand_title
        } else if row.parent_type == "Series" {
            &row.parent_title
        } else {
            &row.title
        }
    } else if (row.media_type == "Audio" || row.media_type == "Track")
        && row.parent_type == "MusicAlbum"
    {
        &row.parent_title
    } else {
        &row.title
    };

    if let Some(cat_item) = target_cat.get_mut(category_title) {
        cat_item.plays += 1;
        cat_item.duration += dur_h;
    } else {
        let title_owned = category_title.to_owned();
        target_cat.insert(
            title_owned.clone(),
            CategorizedItem {
                title: title_owned.clone(),
                name: title_owned,
                item_type: cat_type.to_owned(),
                plays: 1,
                duration: dur_h,
            },
        );
    }

    bump(&mut acc.client_map, &row.client);
    bump(&mut acc.device_map, &row.device);

    let mut app = application_point(&row.client, &row.device);
    if let Some(existing) = acc.application_map.get_mut(&app.name) {
        existing.value += 1;
    } else {
        app.value = 1;
        acc.application_map.insert(app.name.clone(), app);
    }

    let method_lower = row.method.to_ascii_lowercase();
    let clean_method = if method_lower.contains("transcode") {
        "Transcode"
    } else if method_lower.contains("stream") || method_lower.contains("remux") {
        "DirectStream"
    } else {
        "DirectPlay"
    };
    *acc.method_map.entry(clean_method).or_insert(0) += 1;

    if visual_telemetry(&row.media_type) {
        record_visual_telemetry(acc, row);
    }

    for genre in parse_list(&row.genres) {
        if let Some(g_item) = acc.genres_map.get_mut(&genre) {
            g_item.plays += 1;
            g_item.duration += dur_h;
        } else {
            acc.genres_map.insert(
                genre.clone(),
                GenreStatItem {
                    name: genre,
                    plays: 1,
                    duration: dur_h,
                },
            );
        }
    }
    for d in parse_list(&row.directors) {
        *acc.dir_map.entry(d).or_insert(0) += 1;
    }
    for a in parse_list(&row.actors) {
        *acc.act_map.entry(a).or_insert(0) += 1;
    }
    for s in parse_list(&row.studios) {
        *acc.stu_map.entry(s).or_insert(0) += 1;
    }
}

fn record_visual_telemetry(acc: &mut DeepAccumulator, row: &DeepRow) {
    let norm_res = normalize_resolution(&row.resolution);
    bump(&mut acc.res_map, &norm_res);

    let mut audio_lang = normalize_language_tag(&row.audio);
    if !audio_lang.is_empty() {
        if !invalid_telemetry_token(&row.audio_codec) {
            audio_lang.push_str(" (");
            audio_lang.push_str(row.audio_codec.trim());
            audio_lang.push(')');
        }
        bump(&mut acc.audio_map, &audio_lang);
    }

    let mut sub_lang = normalize_language_tag(&row.sub);
    if !sub_lang.is_empty() {
        if !invalid_telemetry_token(&row.sub_codec) {
            sub_lang.push_str(" (");
            sub_lang.push_str(row.sub_codec.trim());
            sub_lang.push(')');
        }
        bump(&mut acc.sub_map, &sub_lang);
    } else if !invalid_telemetry_token(&row.sub_codec) {
        bump(&mut acc.sub_map, row.sub_codec.trim());
    } else {
        bump(&mut acc.sub_map, "None");
    }
}

fn aggregate_deep_rows(rows: &[DeepRow]) -> DetailedDeepInsights {
    let mut acc = DeepAccumulator::default();
    for row in rows {
        record_deep_row(&mut acc, row);
    }

    let mut categorized = BTreeMap::new();
    categorized.insert("movie".to_owned(), sort_limit_categorized(acc.cat_movie, 5));
    categorized.insert(
        "series".to_owned(),
        sort_limit_categorized(acc.cat_series, 5),
    );
    categorized.insert("album".to_owned(), sort_limit_categorized(acc.cat_album, 5));
    categorized.insert("book".to_owned(), sort_limit_categorized(acc.cat_book, 5));

    let mut top_genres: Vec<GenreStatItem> = acc
        .genres_map
        .into_values()
        .map(|mut g| {
            g.duration = round_decimals(g.duration, 1);
            g
        })
        .collect();
    top_genres.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.name.cmp(&b.name)));
    top_genres.truncate(10);

    let mut application_chart_data: Vec<ApplicationPoint> =
        acc.application_map.into_values().collect();
    application_chart_data.sort_by(|a, b| b.value.cmp(&a.value).then_with(|| a.name.cmp(&b.name)));
    application_chart_data.truncate(8);

    let mut top_clients: Vec<ClientStatItem> = acc
        .client_map
        .into_iter()
        .map(|(client_name, count)| ClientStatItem { client_name, count })
        .collect();
    top_clients.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.client_name.cmp(&b.client_name))
    });
    top_clients.truncate(8);

    DetailedDeepInsights {
        categorized,
        top_genres,
        top_clients,
        stream_methods_chart_data: to_named_values(&acc.method_map, 4),
        resolution_chart_data: to_named_values(&acc.res_map, 8),
        device_chart_data: to_named_values(&acc.device_map, 8),
        application_chart_data,
        audio_chart_data: to_named_values(&acc.audio_map, 8),
        subtitle_chart_data: to_named_values(&acc.sub_map, 8),
        top_directors: sort_limit_credits(acc.dir_map, 10),
        top_actors: sort_limit_credits(acc.act_map, 10),
        top_studios: sort_limit_credits(acc.stu_map, 10),
    }
}

fn sort_limit_categorized(
    map: HashMap<String, CategorizedItem>,
    limit: usize,
) -> Vec<CategorizedItem> {
    let mut list: Vec<CategorizedItem> = map
        .into_values()
        .map(|mut item| {
            item.duration = round_decimals(item.duration, 1);
            item
        })
        .collect();
    list.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.title.cmp(&b.title)));
    list.truncate(limit);
    list
}

fn sort_limit_credits(map: HashMap<String, i64>, limit: usize) -> Vec<CreditStatItem> {
    let mut list: Vec<CreditStatItem> = map
        .into_iter()
        .map(|(name, count)| CreditStatItem { name, count })
        .collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    list.truncate(limit);
    list
}

async fn fetch_deep_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<DeepRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query deep insights", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(DeepRow {
                        method: r.try_get(0).ok()?,
                        client: r.try_get(1).ok()?,
                        device: r.try_get(2).ok()?,
                        audio: r.try_get(3).ok()?,
                        sub: r.try_get(4).ok()?,
                        duration_watched: r.try_get(5).ok()?,
                        title: r.try_get(6).ok()?,
                        media_type: r.try_get(7).ok()?,
                        resolution: r.try_get(8).ok()?,
                        genres: r.try_get(9).ok()?,
                        directors: r.try_get(10).ok()?,
                        actors: r.try_get(11).ok()?,
                        studios: r.try_get(12).ok()?,
                        audio_codec: r.try_get(13).ok()?,
                        sub_codec: r.try_get(14).ok()?,
                        parent_title: r.try_get(15).ok()?,
                        parent_type: r.try_get(16).ok()?,
                        grand_title: r.try_get(17).ok()?,
                        grand_type: r.try_get(18).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query deep insights", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(DeepRow {
                        method: r.try_get(0).ok()?,
                        client: r.try_get(1).ok()?,
                        device: r.try_get(2).ok()?,
                        audio: r.try_get(3).ok()?,
                        sub: r.try_get(4).ok()?,
                        duration_watched: r.try_get(5).ok()?,
                        title: r.try_get(6).ok()?,
                        media_type: r.try_get(7).ok()?,
                        resolution: r.try_get(8).ok()?,
                        genres: r.try_get(9).ok()?,
                        directors: r.try_get(10).ok()?,
                        actors: r.try_get(11).ok()?,
                        studios: r.try_get(12).ok()?,
                        audio_codec: r.try_get(13).ok()?,
                        sub_codec: r.try_get(14).ok()?,
                        parent_title: r.try_get(15).ok()?,
                        parent_type: r.try_get(16).ok()?,
                        grand_title: r.try_get(17).ok()?,
                        grand_type: r.try_get(18).ok()?,
                    })
                })
                .collect())
        }
    }
}
