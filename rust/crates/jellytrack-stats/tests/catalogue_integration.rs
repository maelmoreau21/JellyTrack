//! SQLite integration tests for the statistics that depend on the catalogue:
//! library names, excluded libraries, inherited credits, and metadata audit.
//!
//! Mirrors Go's `internal/stats/*_test.go`.

use std::collections::HashSet;

use chrono::{Duration, Utc};
use jellytrack_db::{TestDatabase, format_utc};
use jellytrack_stats::{
    DashboardFilter, get_detailed_deep_insights, get_full_dashboard, get_granular_analysis,
    get_metadata_audit, get_peak_predictions, get_predictions,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn library_charts_use_actual_names_and_scoped_parents() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','One','http://one'),('other','jo','Other','http://other')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','User')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","collectionType","parentId","durationMs") VALUES
 ('film','s','jf','Film','Movie','Films','movies',NULL,600000),
 ('kid','s','jk','Enfant','Movie','Films enfants','movies',NULL,600000),
 ('album','s','ja','Album','MusicAlbum','Musiques','music',NULL,NULL),
 ('track','s','jt','Track','Audio',NULL,'music','ja',600000),
 ('series','s','jseries','Series','Series','Séries','tvshows',NULL,NULL),
 ('season','s','jseason','Season','Season',NULL,'tvshows','jseries',NULL),
 ('episode','s','je','Episode','Episode',NULL,'tvshows','season',600000),
 ('unknown','s','jx','Unknown','Movie',NULL,'movies',NULL,600000),
 ('foreign','other','ja','Foreign album','MusicAlbum','Autre musique','music',NULL,NULL)"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    for (i, id) in ["film", "kid", "track", "episode", "unknown"]
        .iter()
        .enumerate()
    {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","playMethod") VALUES(?,'s','u',?,300,'DirectPlay')"#,
        )
        .bind(format!("p{i}"))
        .bind(id)
        .execute(pool)
        .await?;
    }

    let result = get_granular_analysis(
        tdb.db(),
        &DashboardFilter {
            time_range: "all".to_owned(),
            ..Default::default()
        },
    )
    .await?;

    let expected: HashSet<&str> = ["Films", "Films enfants", "Musiques", "Séries", "Unknown"]
        .into_iter()
        .collect();
    assert_eq!(result.collections.len(), expected.len());
    assert_eq!(result.drop_off_data.len(), expected.len());
    for name in &result.collections {
        assert!(expected.contains(name.as_str()), "unexpected name {name:?}");
    }
    for point in &result.drop_off_data {
        assert!(
            expected.contains(point.time.as_str()) && point.completion == 50,
            "unexpected drop_off point {point:?}"
        );
    }

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn metadata_audit_excludes_music_containers_and_archived_video() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    sqlx::query(r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#)
        .execute(pool)
        .await?;
    sqlx::query(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","resolution","isAvailable") VALUES('music','s','music','Music','Audio',NULL,1),('album','s','album','Album','MusicAlbum',NULL,1),('series','s','series','Series','Series',NULL,1),('gone','s','gone','Gone','Movie',NULL,0),('current','s','current','Movie','Movie','Unknown',1)"#,
    )
    .execute(pool)
    .await?;

    let audit = get_metadata_audit(tdb.db()).await?;
    assert_eq!(audit.missing_resolution, 1);
    assert_eq!(audit.total_media, 4);

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn excluded_libraries_in_global_settings_and_deep_credits_inheritance() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    let now_str = format_utc(Utc::now() - Duration::minutes(30));
    for q in [
        r#"INSERT INTO "GlobalSettings"("id","excludedLibraries") VALUES('global','["Private"]')"#,
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','Main','http://jf')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','ju1','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","durationMs","genres","directors","actors","studios") VALUES
            ('series1','s1','jf-series','Breaking Bad','Series','Series',NULL,'["Drama"]','["Vince Gilligan"]','["Bryan Cranston"]','["AMC"]'),
            ('season1','s1','jf-season','Season 1','Season','Series',NULL,'[]','[]','[]','[]'),
            ('ep1','s1','jf-ep','Pilot','Episode','Series',3000000,'["Crime"]','[]','[]','[]'),
            ('priv1','s1','jf-priv','Secret','Movie','Private',3600000,'["Secret"]','["Hidden"]','[]','[]')"#,
        r#"UPDATE "Media" SET "parentId"='jf-series' WHERE "id"='season1'"#,
        r#"UPDATE "Media" SET "parentId"='season1' WHERE "id"='ep1'"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    for (id, media_id) in [("p_ep", "ep1"), ("p_priv", "priv1")] {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","deviceName","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec","durationWatched","startedAt") VALUES(?,'s1','u1',?,'DirectPlay','Jellyfin Web','Firefox on Linux','fre','aac','eng','srt',1800,?)"#,
        )
        .bind(id)
        .bind(media_id)
        .bind(&now_str)
        .execute(pool)
        .await?;
    }

    let filter = DashboardFilter {
        time_range: "7d".to_owned(),
        ..Default::default()
    };

    // Private library excluded from dashboard and deep insights
    let dash = get_full_dashboard(tdb.db(), &filter).await?;
    assert_eq!(dash.total_plays, 1);

    let deep = get_detailed_deep_insights(tdb.db(), &filter).await?;
    assert_eq!(deep.categorized["series"].len(), 1);
    assert_eq!(deep.categorized["series"][0].title, "Breaking Bad");
    assert_eq!(deep.categorized["movie"], vec![]);
    assert_eq!(deep.top_directors.len(), 1);
    assert_eq!(deep.top_directors[0].name, "Vince Gilligan");
    assert_eq!(deep.top_actors[0].name, "Bryan Cranston");
    assert_eq!(deep.top_studios[0].name, "AMC");
    assert_eq!(deep.application_chart_data.len(), 1);
    assert_eq!(
        deep.application_chart_data[0].name,
        "Jellyfin Web · Firefox on Linux"
    );
    assert_eq!(deep.audio_chart_data[0].name, "FR (aac)");
    assert_eq!(deep.subtitle_chart_data[0].name, "EN (srt)");

    // Predictions & peak predictions smoke check
    let pred = get_predictions(tdb.db()).await?;
    assert!(pred.daily_estimated_views >= 0.0);
    let peaks = get_peak_predictions(tdb.db()).await?;
    assert_ne!(peaks.len(), 0);

    tdb.close().await?;
    Ok(())
}
