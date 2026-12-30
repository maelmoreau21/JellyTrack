//! Every public statistic must also run on PostgreSQL, whose types are strict.

use jellytrack_db::TestDatabase;
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_stats::cleanup::{consolidate_playback_history, purge_expired, telemetry_retention};
use jellytrack_stats::{
    DashboardFilter, SqlParam, bind_postgres_query, get_cumulative_completion,
    get_detailed_deep_insights, get_full_dashboard, get_granular_analysis, get_metadata_audit,
    get_network_analysis, get_peak_predictions, get_predictions,
};
use sqlx::Row;

#[tokio::test]
async fn statistics_and_maintenance_run_on_postgres() -> Result<(), Box<dyn std::error::Error>> {
    let Some(tdb) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV).await? else {
        return Ok(());
    };
    let db = tdb.db();
    let sqlx_pool = match db {
        jellytrack_db::Database::Postgres(pool) => pool,
        jellytrack_db::Database::Sqlite(_) => return Err("expected postgres".into()),
    };
    for sql in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','U')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","genres","libraryName") VALUES('m','s','jm','Film','Movie',7200000,ARRAY['Drama'],'Films'),('x','s','jx','Hidden','Movie',7200000,ARRAY['Drama'],'Secret')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","durationWatched","startedAt","endedAt") VALUES
            ('p1','s','u','m','DirectPlay','Web',1800,now()-interval '40 minutes',now()-interval '20 minutes'),
            ('p2','s','u','m','Transcode','Web',1800,now()-interval '10 minutes',now()),
            ('p3','s','u','x','DirectPlay','Web',1800,now()-interval '10 minutes',now())"#,
    ] {
        sqlx::query(sql).execute(sqlx_pool).await?;
    }

    let filter = DashboardFilter {
        time_range: "7d".to_owned(),
        server_ids: vec!["s".to_owned()],
        excluded_libraries: vec!["Secret".to_owned()],
        ..Default::default()
    };
    let dashboard = get_full_dashboard(db, &filter).await?;
    assert_eq!(dashboard.total_plays, 2);
    assert_eq!(dashboard.top_users.len(), 1);
    assert_eq!(dashboard.top_media.len(), 1);
    assert_eq!(dashboard.yearly_heatmap.library_types, ["Movie"]);
    assert_eq!(get_cumulative_completion(db, &filter).await?.len(), 1);
    assert_eq!(
        get_detailed_deep_insights(db, &filter).await?.top_genres[0].plays,
        2
    );
    get_granular_analysis(db, &filter).await?;
    get_network_analysis(db, &filter).await?;
    get_peak_predictions(db).await?;
    get_predictions(db).await?;
    assert_eq!(get_metadata_audit(db).await?.total_media, 2);

    let params = [SqlParam::Text("u".to_owned()), SqlParam::Int(1)];
    let page = bind_postgres_query(
        sqlx::query(r#"SELECT "id" FROM "PlaybackHistory" WHERE "userId"=$1 LIMIT $2"#),
        &params,
    )
    .fetch_all(sqlx_pool)
    .await?;
    assert_eq!(page.len(), 1);
    page[0].try_get::<String, _>(0)?;

    assert_eq!(
        consolidate_playback_history(db, 60).await?.sessions_pruned,
        1
    );
    telemetry_retention(db, 90).await?;

    for sql in [
        r#"INSERT INTO "AuthSession"("id","username","role","expiresAt") VALUES('old','u','user',now()-interval '1 day'),('new','u','user',now()+interval '1 day')"#,
        r#"INSERT INTO "AccountLinkProof"("hash","accountId","sessionId","expiresAt") VALUES('old','u','new','2020-01-01T00:00:00Z'),('new','u','new','2999-01-01T00:00:00Z')"#,
    ] {
        sqlx::query(sql).execute(sqlx_pool).await?;
    }
    assert_eq!(purge_expired(db).await?, 2);

    tdb.close().await?;
    Ok(())
}
