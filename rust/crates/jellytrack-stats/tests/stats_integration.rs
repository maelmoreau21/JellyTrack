//! SQLite integration tests for `jellytrack_stats` dashboard, analytics,
//! filters, and completion parity.

use std::collections::HashMap;

use chrono::{Duration, Utc};
use jellytrack_db::{TestDatabase, format_utc};
use jellytrack_stats::{
    DashboardFilter, completion_filter_clause, get_cumulative_completion,
    get_detailed_deep_insights, get_full_dashboard, get_granular_analysis, get_network_analysis,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn dashboard_concurrent_boundary_parity() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://fixture')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','U')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES('m','s','jm','M','Movie',60000)"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES('a','s','u','m','DirectPlay',60,'1969-12-31T23:59:00Z','1970-01-01T00:00:00Z'),('b','s','u','m','DirectPlay',60,'1970-01-01T00:00:00Z','1970-01-01T00:01:00Z')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let result = get_full_dashboard(
        tdb.db(),
        &DashboardFilter {
            time_range: "all".to_owned(),
            ..Default::default()
        },
    )
    .await?;

    assert_eq!(result.total_plays, 2);
    assert_eq!(result.peak_concurrent_streams, 2);
    let loads: HashMap<&str, i32> = result
        .server_load_data
        .iter()
        .map(|p| (p.time.as_str(), p.peak_streams))
        .collect();
    assert_eq!(loads.get("12/1969").copied(), Some(1));
    assert_eq!(loads.get("01/1970").copied(), Some(2));

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn full_dashboard_empty_database_resilience() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let res = get_full_dashboard(
        tdb.db(),
        &DashboardFilter {
            time_range: "7d".to_owned(),
            ..Default::default()
        },
    )
    .await?;

    assert_eq!(res.total_plays, 0);
    assert_eq!(res.total_users, 0);
    assert_eq!(res.hourly_chart_data.len(), 24);
    assert_eq!(res.day_of_week_chart_data.len(), 7);
    assert_eq!(res.direct_play_percent, 100);

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn full_dashboard_populated_and_json_contract() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;
    let start_str = format_utc(Utc::now() - Duration::hours(2));

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','HomeServer','http://jf')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','jfu1','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","genres") VALUES('m1','s1','jfm1','Inception','Movie',7200000,'["Sci-Fi","Action"]')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    sqlx::query(
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","durationWatched","startedAt") VALUES('p1','s1','u1','m1','DirectPlay','Android TV',3600,?)"#,
    )
    .bind(&start_str)
    .execute(pool)
    .await?;

    let res = get_full_dashboard(
        tdb.db(),
        &DashboardFilter {
            time_range: "7d".to_owned(),
            ..Default::default()
        },
    )
    .await?;

    assert_eq!(res.total_plays, 1);
    assert!((res.hours_watched - 1.0).abs() < f64::EPSILON);
    assert_eq!(res.direct_play_percent, 100);
    assert_eq!(res.breakdown.movie_views, 1);
    assert_eq!(res.top_users.len(), 1);
    assert_eq!(res.top_users[0].username, "Alice");
    assert_eq!(res.platform_chart_data.len(), 1);
    assert_eq!(res.platform_chart_data[0].name, "Android TV");
    assert_eq!(res.client_category_data.len(), 1);
    assert_eq!(res.client_category_data[0].category, "TV");

    // The interface reads these camelCase names
    let json = serde_json::to_value(&res)?;
    assert_eq!(json["periodDays"], 7);
    assert_eq!(json["totalPlays"], 1);
    assert_eq!(json["hoursWatched"], 1.0);
    assert_eq!(json["directPlayPercent"], 100);
    assert_eq!(json["peakConcurrentStreams"], 1);
    assert_eq!(json["breakdown"]["movieViews"], 1);
    assert_eq!(json["topUsers"][0]["jellyfinUserId"], "jfu1");
    assert!(json.get("yearlyHeatmap").is_some());
    assert!(json["yearlyHeatmap"].get("dataByType").is_some());

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn most_watched_titles_group_episodes_and_servers() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','Home','http://a'),('s2','jf2','Cabin','http://b')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','ju1','Alice'),('u2','s2','ju2','Bob')"#,
        // The season is linked by its Jellyfin ID and the series by its internal one: both exist.
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","parentId") VALUES
            ('show','s1','j-show','Severance','Series',NULL),
            ('season','s1','j-season','Season 1','Season','show'),
            ('e1','s1','j-e1','Episode 1','Episode','j-season'),
            ('e2','s1','j-e2','Episode 2','Episode','j-season'),
            ('film-a','s1','j-film-a','Inception','Movie',NULL),
            ('film-b','s2','j-film-b','Inception','Movie',NULL),
            ('unseen','s1','j-unseen','Unseen','Movie',NULL)"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    let started = format_utc(Utc::now() - Duration::hours(2));
    let old = format_utc(Utc::now() - Duration::days(40));
    for (id, server, user, media, seconds, at) in [
        ("p1", "s1", "u1", "e1", 3600, &started),
        ("p2", "s1", "u1", "e2", 3600, &started),
        ("p3", "s1", "u1", "film-a", 1800, &started),
        ("p4", "s2", "u2", "film-b", 3600, &started),
        ("p5", "s1", "u1", "unseen", 36000, &old),
    ] {
        sqlx::query(r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt") VALUES(?,?,?,?,'DirectPlay',?,?)"#)
            .bind(id).bind(server).bind(user).bind(media).bind(seconds).bind(at)
            .execute(pool)
            .await?;
    }

    let filter = DashboardFilter {
        time_range: "7d".to_owned(),
        ..Default::default()
    };
    let top = get_full_dashboard(tdb.db(), &filter).await?.top_media;
    let rows: Vec<(&str, &str, f64, i64)> = top
        .iter()
        .map(|m| (m.id.as_str(), m.server_id.as_str(), m.hours, m.plays))
        .collect();
    assert_eq!(rows, [("show", "s1", 2.0, 2), ("film-b", "s2", 1.5, 2)]);

    let json = serde_json::to_value(&top[0])?;
    assert_eq!(json["type"], "Series");
    assert_eq!(json["jellyfinMediaId"], "j-show");

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn granular_and_network_analysis_and_dual_json_keys() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;
    let start_str = format_utc(Utc::now() - Duration::hours(3));

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','HomeServer','http://jf')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','jfu1','Bob')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","resolution") VALUES('m1','s1','jfm1','Big Movie','Movie',7200000,'1080p')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    sqlx::query(
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","durationWatched","startedAt","subtitleLanguage","subtitleCodec") VALUES('p1','s1','u1','m1','Transcode','Jellyfin Web',3600,?,'fre','ass')"#,
    )
    .bind(&start_str)
    .execute(pool)
    .await?;

    let filter = DashboardFilter {
        time_range: "7d".to_owned(),
        ..Default::default()
    };

    let gran = get_granular_analysis(tdb.db(), &filter).await?;
    assert_eq!(gran.hourly_data.len(), 24);
    assert_eq!(gran.heatmap_data.len(), 168);

    let netw = get_network_analysis(tdb.db(), &filter).await?;
    assert_eq!(netw.stats.transcode_sessions, 1);
    assert_eq!(netw.coupable_table.len(), 1);
    assert_eq!(netw.coupable_table[0].main_reason, "subtitlesBurnIn");

    // Verify dual PascalCase + camelCase NetworkHourly JSON contract
    let net_json = serde_json::to_value(&netw)?;
    let first_hour = &net_json["hourlyData"][0];
    assert!(first_hour.get("DirectPlay").is_some());
    assert!(first_hour.get("directPlay").is_some());
    assert!(first_hour.get("Transcode").is_some());
    assert!(first_hour.get("transcode").is_some());
    assert!(first_hour.get("DirectStream").is_some());
    assert!(first_hour.get("directStream").is_some());

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn today_counts_sqlite_and_iso_date_formats() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','U')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','M','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","playMethod","startedAt") VALUES('sqlite','s','u','m',1800,'DirectPlay',datetime('now')),('iso','s','u','m',1800,'DirectPlay',strftime('%Y-%m-%dT%H:%M:%SZ','now')),('yesterday','s','u','m',1800,'DirectPlay',datetime('now','-1 day'))"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let res = get_full_dashboard(
        tdb.db(),
        &DashboardFilter {
            time_range: "30d".to_owned(),
            ..Default::default()
        },
    )
    .await?;

    assert_eq!(res.today_plays, 2);
    assert_eq!(res.today_hours, "1.0");
    assert_eq!(res.today_active_users, 1);

    tdb.close().await?;
    Ok(())
}

fn filter_test_cases() -> Vec<(&'static str, DashboardFilter, i64)> {
    vec![
        (
            "7d",
            DashboardFilter {
                time_range: "7d".to_owned(),
                media_type: "Movie".to_owned(),
                server_ids: vec!["s1".to_owned()],
                ..Default::default()
            },
            1,
        ),
        (
            "90d",
            DashboardFilter {
                time_range: "90d".to_owned(),
                media_type: "Movie".to_owned(),
                server_ids: vec!["s1".to_owned()],
                ..Default::default()
            },
            2,
        ),
        (
            "365d",
            DashboardFilter {
                time_range: "365d".to_owned(),
                media_type: "Movie".to_owned(),
                server_ids: vec!["s1".to_owned()],
                ..Default::default()
            },
            2,
        ),
        (
            "all",
            DashboardFilter {
                time_range: "all".to_owned(),
                media_type: "Movie".to_owned(),
                server_ids: vec!["s1".to_owned()],
                ..Default::default()
            },
            3,
        ),
        (
            "series includes episodes",
            DashboardFilter {
                time_range: "all".to_owned(),
                media_type: "Series".to_owned(),
                server_ids: vec!["s1".to_owned()],
                ..Default::default()
            },
            1,
        ),
        (
            "multiple category exclusions",
            DashboardFilter {
                time_range: "all".to_owned(),
                excluded_types: vec![
                    "Movie".to_owned(),
                    "MusicAlbum".to_owned(),
                    "Book".to_owned(),
                ],
                server_ids: vec!["s1".to_owned()],
                ..Default::default()
            },
            1,
        ),
        (
            "24h alias",
            DashboardFilter {
                time_range: "1d".to_owned(),
                ..Default::default()
            },
            0,
        ),
    ]
}

#[tokio::test]
async fn analytics_honor_period_media_and_server_filters() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','One','http://one'),('s2','jf2','Two','http://two')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES('m1','s1','jf1','Movie','Movie',3600000),('m2','s1','jf2','Episode','Episode',3600000),('m3','s2','jf3','Other','Movie',3600000)"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let now = Utc::now();
    for (id, server, media, age) in [
        ("0", "s1", "m1", 2_i64),
        ("1", "s1", "m1", 50),
        ("2", "s1", "m1", 400),
        ("3", "s1", "m2", 2),
        ("4", "s2", "m3", 2),
    ] {
        let start = now - Duration::days(age);
        let end = start + Duration::hours(1);
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES(?,?,?,'DirectPlay',1800,?,?)"#,
        )
        .bind(id)
        .bind(server)
        .bind(media)
        .bind(format_utc(start))
        .bind(format_utc(end))
        .execute(pool)
        .await?;
    }

    for (name, filter, want) in filter_test_cases() {
        let network = get_network_analysis(tdb.db(), &filter).await?;
        assert_eq!(network.stats.total_sessions, want, "network case {name}");

        let granular = get_granular_analysis(tdb.db(), &filter).await?;
        let plays: i64 = granular.hourly_data.iter().map(|h| h.plays).sum();
        assert_eq!(plays, want, "granular case {name}");

        let deep = get_detailed_deep_insights(tdb.db(), &filter).await?;
        let count: i64 = deep.top_clients.iter().map(|c| c.count).sum();
        assert_eq!(count, want, "deep case {name}");

        if filter.time_range == "all"
            && (filter.media_type == "Series" || !filter.excluded_types.is_empty())
        {
            let dash = get_full_dashboard(tdb.db(), &filter).await?;
            assert_eq!(dash.media, 1, "catalog scope case {name}");
            assert_eq!(dash.total_plays, want, "dashboard case {name}");
            let series_total: i64 = dash
                .yearly_heatmap
                .data_by_type
                .get("Series")
                .map_or(0, |cells| cells.iter().map(|c| c.count).sum());
            assert_eq!(series_total, 1, "yearly series case {name}");
            assert!(
                !dash.yearly_heatmap.data_by_type.contains_key("Movie"),
                "yearly map included another media family in case {name}"
            );
        }
    }

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn custom_analytics_bounds_include_end_day_but_exclude_next_midnight() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','One','http://one')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jf','Movie','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod","durationWatched","startedAt") VALUES('a','s','m','DirectPlay',1800,'2026-01-02T23:59:59Z'),('b','s','m','DirectPlay',1800,'2026-01-03T00:00:00Z')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let filter = DashboardFilter {
        time_range: "custom".to_owned(),
        from: "2026-01-02".to_owned(),
        to: "2026-01-02".to_owned(),
        ..Default::default()
    };
    let network = get_network_analysis(tdb.db(), &filter).await?;
    assert_eq!(network.stats.total_sessions, 1);

    let dash = get_full_dashboard(tdb.db(), &filter).await?;
    assert_eq!(dash.total_plays, 1);

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn cumulative_completion_uses_all_history_without_merging_users_or_servers() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','One','http://one'),('s2','js2','Two','http://two')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice'),('v','s','jv','Alice'),('u2','s2','ju','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","collectionType") VALUES('m','s','jm','Movie','Movie',600000,'movies'),('m2','s2','jm','Movie','Movie',600000,'movies'),('a','s','ja','Music','Audio',600000,'music'),('unknown','s','jx','Unknown','Movie',NULL,'movies')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let now = Utc::now();
    let seed = [
        ("0", "u", "s", "m", 300_i64, 30_i64),
        ("1", "u", "s", "m", 200, 0),
        ("2", "v", "s", "m", 60, 0),
        ("3", "u2", "s2", "m2", 120, 0),
        ("4", "u", "s", "a", 200, 0),
        ("5", "u", "s", "unknown", 300, 0),
    ];
    for (id, user, server, media, seconds, age) in seed {
        let at = format_utc(now - Duration::days(age));
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES(?,?,?,?,'DirectPlay',?,?,?)"#,
        )
        .bind(id)
        .bind(server)
        .bind(user)
        .bind(media)
        .bind(seconds)
        .bind(&at)
        .bind(&at)
        .execute(pool)
        .await?;
    }

    let filter = DashboardFilter {
        time_range: "7d".to_owned(),
        ..Default::default()
    };
    let entries = get_cumulative_completion(tdb.db(), &filter).await?;
    assert_eq!(entries.len(), 4);

    let mut buckets: HashMap<String, String> = HashMap::new();
    for e in &entries {
        buckets.insert(format!("{}:{}", e.user_id, e.media_id), e.bucket.clone());
        if e.user_id == "u" && e.media_id == "m" {
            assert_eq!(e.watched_seconds, 500);
        }
    }
    for (key, want) in [
        ("u:m", "completed"),
        ("v:m", "abandoned"),
        ("u2:m2", "partial"),
        ("u:a", "partial"),
    ] {
        assert_eq!(buckets.get(key).map(String::as_str), Some(want));
    }

    let seven_days_ago = format_utc(now - Duration::days(7));
    for bucket in ["completed", "partial", "abandoned", "skipped"] {
        let clause = completion_filter_clause("p", "m", bucket, "", false)?;
        let q = format!(
            r#"SELECT DISTINCT p."userId",p."serverId",p."mediaId" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" WHERE p."startedAt">=? AND {clause}"#
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(&*q))
            .bind(&seven_days_ago)
            .fetch_all(pool)
            .await?;
        let wanted = entries.iter().filter(|e| e.bucket == bucket).count();
        assert_eq!(rows.len(), wanted, "drilldown mismatch for bucket {bucket}");
    }

    let granular = get_granular_analysis(tdb.db(), &filter).await?;
    let counts: HashMap<&str, f64> = granular
        .drop_segments
        .iter()
        .map(|s| (s.name.as_str(), s.value))
        .collect();
    assert_eq!(counts.get("finished").copied(), Some(1.0));
    assert_eq!(counts.get("almost").copied(), Some(2.0));
    assert_eq!(counts.get("abandoned").copied(), Some(1.0));
    assert_eq!(counts.get("skipped").copied(), Some(0.0));

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn granular_and_network_keep_short_sessions_and_round_after_summing() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','One','http://one')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES('m','s','jm','Movie','Movie',600000)"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let at = format_utc(Utc::now());
    for i in 0..4 {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod","durationWatched","startedAt","endedAt","clientName","deviceName","audioLanguage","audioCodec","subtitleCodec") VALUES(?,'s','m','Transcode',10,?,?,'Browser','Living room','fre','aac','ass')"#,
        )
        .bind(i.to_string())
        .bind(&at)
        .bind(&at)
        .execute(pool)
        .await?;
    }

    let filter = DashboardFilter {
        time_range: "7d".to_owned(),
        ..Default::default()
    };
    let g = get_granular_analysis(tdb.db(), &filter).await?;
    assert_ne!(g.daily_data.len(), 0);
    let measured: f64 = g
        .daily_data
        .iter()
        .filter_map(|d| d.get("totalDuration").and_then(serde_json::Value::as_f64))
        .sum();
    assert!((measured - 0.01).abs() < 1e-9, "measured={measured}");

    let plays: i64 = g.hourly_data.iter().map(|h| h.plays).sum();
    assert_eq!(plays, 4);

    let n = get_network_analysis(tdb.db(), &filter).await?;
    assert_eq!(n.stats.total_sessions, 4);

    let d = get_full_dashboard(tdb.db(), &filter).await?;
    assert_eq!(d.total_plays, 0);

    tdb.close().await?;
    Ok(())
}
