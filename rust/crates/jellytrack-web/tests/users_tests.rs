#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

//! Integration tests for `jellytrack_web::routes::users`:
//! - `GET /api/users` (admin pagination, meaningful sessions, inactive accounts)
//! - `GET /api/users/{id}` (self/admin resolution, UUID aliases, ambiguous 409,
//!   profile stats/activity30d/charts/history filtering/export/telemetry enrichment)
//! - Pure unit tests for `aggregate_profile_sessions`, `mark_profile_reconnections`,
//!   and tie-breaking rules.

#[path = "support/users.rs"]
mod support;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use chrono::{TimeZone as _, Utc};
use chrono_tz::UTC;
use jellytrack_auth::Principal;
use jellytrack_web::enrichment::mark_profile_reconnections;
use jellytrack_web::routes::users::profile::{ProfileSession, aggregate_profile_sessions};
use serde_json::{Map, Value, json};
use tower::ServiceExt as _;

use support::{body_json, make_app, session_cookie, spawn_mock_jellyfin};

#[tokio::test]
async fn users_list_historical_meaningful_sessions_and_inactive_accounts() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    for sql in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','Server','http://jf')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username","isActive","lastActive") VALUES('u','s','jfu','Active',1,'2026-10-01T00:00:00Z'),('empty','s','jfe','Empty',0,'2026-10-08T00:00:00Z')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jfm','Film','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","clientName","startedAt","endedAt") VALUES('p1','s','u','m','Transcode',1200,'Zeta','2026-10-01T10:00:00Z','2026-10-01T11:00:00Z'),('p2','s','u','m','Transcode',1200,'Alpha','2026-10-02T10:00:00Z','2026-10-02T11:00:00Z'),('p3','s','u','m','DirectPlay',1200,'Beta','2026-10-03T10:00:00Z','2026-10-03T11:00:00Z'),('zap','s','u','m','DirectPlay',10,'Zeta','2026-10-09T10:00:00Z','2026-10-09T10:00:10Z'),('ezap','s','empty','m','DirectPlay',10,'Zeta','2026-10-08T10:00:00Z','2026-10-08T10:00:10Z')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    let (admin_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "admin".to_owned(),
            role: "super_admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    // Non-admin receives 403
    let (user_cookie, _) = session_cookie(&state, Principal::new("Active", "user")).await;
    let forbid_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbid_resp.status(), StatusCode::FORBIDDEN);

    // Page 1: Active user with meaningful stats
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users?limit=1")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let data = body_json(resp).await;
    assert_eq!(data["total"], 2);
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let u = &items[0];
    assert_eq!(u["totalHours"], 1.0);
    assert_eq!(u["sessionsCount"], 3);
    assert_eq!(u["transcodeRatio"], 67);
    assert_eq!(u["favoriteClient"], "Alpha");
    assert_eq!(u["lastActive"], "2026-10-09T10:00:10Z");

    // Page 2: inactive/no meaningful history account
    let resp2 = app
        .oneshot(
            Request::builder()
                .uri("/api/users?limit=1&offset=1")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let data2 = body_json(resp2).await;
    let items2 = data2["items"].as_array().unwrap();
    assert_eq!(items2.len(), 1);
    assert_eq!(items2[0]["id"], "empty");
    assert!(items2[0]["lastActive"].is_null());
    assert_eq!(items2[0]["favoriteClient"], "Inconnu");
}

#[test]
fn profile_separates_cards_and_charts_and_uses_cumulative_completion() {
    let sessions = vec![
        ProfileSession {
            media_id: "movie".to_owned(),
            jellyfin_media_id: "film".to_owned(),
            title: "Film".to_owned(),
            kind: "Movie".to_owned(),
            duration: 2400,
            runtime: 6_000_000,
            method: "DirectPlay".to_owned(),
            source: "playback".to_owned(),
            started: "2026-10-08T12:00:00Z".to_owned(),
            ended: Some("2026-10-08T13:00:00Z".to_owned()),
            client: Some("Web".to_owned()),
            device: Some("Browser".to_owned()),
            genres: Some(r#"["Action"]"#.to_owned()),
            bitrate: Some(8_000_000),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "movie".to_owned(),
            jellyfin_media_id: "film".to_owned(),
            title: "Film".to_owned(),
            kind: "Movie".to_owned(),
            duration: 2400,
            runtime: 6_000_000,
            method: "DirectStream".to_owned(),
            source: "playback".to_owned(),
            started: "2026-10-09T13:00:00Z".to_owned(),
            ended: Some("2026-10-09T14:00:00Z".to_owned()),
            client: Some("Web".to_owned()),
            genres: Some(r#"["Action"]"#.to_owned()),
            bitrate: Some(4000),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "audio".to_owned(),
            jellyfin_media_id: "track".to_owned(),
            title: "Song".to_owned(),
            kind: "Audio".to_owned(),
            duration: 60,
            runtime: 100_000,
            method: "DirectPlay".to_owned(),
            source: "playback".to_owned(),
            started: "2026-10-09T13:00:00Z".to_owned(),
            ended: Some("2026-10-09T13:01:00Z".to_owned()),
            client: Some("Phone".to_owned()),
            genres: Some(r#"["Pop"]"#.to_owned()),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "zap".to_owned(),
            kind: "Movie".to_owned(),
            duration: 10,
            runtime: 100_000,
            source: "playback".to_owned(),
            method: "Transcode".to_owned(),
            started: "2026-10-09T14:00:00Z".to_owned(),
            ended: Some("2026-10-09T14:00:10Z".to_owned()),
            client: Some("TV".to_owned()),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "unknown".to_owned(),
            duration: 0,
            source: "download".to_owned(),
            method: "Download".to_owned(),
            started: "2026-10-09T14:00:00Z".to_owned(),
            ended: Some("2026-10-09T14:00:00Z".to_owned()),
            ..ProfileSession::default()
        },
    ];

    let now = Utc.with_ymd_and_hms(2026, 10, 9, 18, 0, 0).unwrap();
    let (stats, activity, charts) = aggregate_profile_sessions(&sessions, now, UTC);

    assert_eq!(stats["sessionsCount"], 4);
    assert_eq!(stats["totalHours"], 1.4);
    assert_eq!(stats["averageCompletion"], 47.0);
    assert_eq!(stats["bestStreak"], 2);
    assert_eq!(stats["uniqueMovies"], 1);
    assert_eq!(stats["uniqueAudio"], 1);

    assert_eq!(activity.len(), 30);
    assert_eq!(activity[29]["hours"], 0.7);
    assert_eq!(charts["directPlayRatio"], 40);
    assert_eq!(charts["averageBitrateKbps"], 6000.0);

    let completion = charts["completion"].as_array().unwrap();
    assert_eq!(completion.len(), 2);
    assert_eq!(completion[0]["name"], "completed");
    assert_eq!(completion[0]["value"], 2);
    assert_eq!(completion[1]["name"], "abandoned");

    let (empty, _, empty_charts) = aggregate_profile_sessions(&[], Utc::now(), UTC);
    assert!(empty["lastActive"].is_null());
    assert!(empty["mostWatched"].is_null());
    assert!(empty_charts["averageBitrateKbps"].is_null());
    assert_eq!(empty_charts["hasHistory"], false);
    assert_eq!(empty_charts["completion"].as_array().unwrap().len(), 0);
}

#[test]
fn profile_reconnections_and_favorite_ties_keep_the_first_session() {
    let mk = |id: &str, user: &str, server: &str, media: &str, started: &str, ended: Value| {
        let mut m = Map::new();
        m.insert("id".to_owned(), Value::String(id.to_owned()));
        m.insert("userId".to_owned(), Value::String(user.to_owned()));
        m.insert("serverId".to_owned(), Value::String(server.to_owned()));
        m.insert("mediaId".to_owned(), Value::String(media.to_owned()));
        m.insert("startedAt".to_owned(), Value::String(started.to_owned()));
        m.insert("endedAt".to_owned(), ended);
        m
    };

    let mut page = vec![
        mk(
            "previous",
            "u",
            "s",
            "m",
            "2026-10-09T09:00:00Z",
            json!("2026-10-09T10:00:00Z"),
        ),
        mk(
            "long-reconnection",
            "u",
            "s",
            "m",
            "2026-10-09T10:00:30Z",
            json!("2026-10-09T11:00:00Z"),
        ),
        mk(
            "outside-window",
            "u",
            "s",
            "m",
            "2026-10-09T11:00:31Z",
            json!("2026-10-09T12:00:00Z"),
        ),
        mk(
            "other-user",
            "other",
            "s",
            "m",
            "2026-10-09T10:00:01Z",
            json!("2026-10-09T10:00:05Z"),
        ),
        mk(
            "missing-end",
            "open",
            "s",
            "m",
            "2026-10-09T10:00:01Z",
            Value::Null,
        ),
        mk(
            "after-missing-end",
            "open",
            "s",
            "m",
            "2026-10-09T10:00:02Z",
            json!("2026-10-09T11:00:00Z"),
        ),
    ];
    mark_profile_reconnections(&mut page);
    for (idx, row) in page.iter().enumerate() {
        assert_eq!(row["isReconnection"], Value::Bool(idx == 1));
    }

    // Predecessor outside visible page is excluded
    mark_profile_reconnections(&mut page[1..2]);
    assert_eq!(page[1]["isReconnection"], Value::Bool(false));

    // Ties preserve historical first-session insertion order
    let tied = vec![
        ProfileSession {
            media_id: "late".to_owned(),
            kind: "Movie".to_owned(),
            client: Some("Zeta".to_owned()),
            device: Some("TV".to_owned()),
            started: "2026-10-09T13:00:00Z".to_owned(),
            duration: 120,
            source: "playback".to_owned(),
            genres: Some(r#"["Zeta"]"#.to_owned()),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "early".to_owned(),
            kind: "Audio".to_owned(),
            client: Some("Alpha".to_owned()),
            device: Some("Phone".to_owned()),
            started: "2026-10-08T00:00:00Z".to_owned(),
            duration: 120,
            source: "playback".to_owned(),
            genres: Some(r#"["Alpha"]"#.to_owned()),
            ..ProfileSession::default()
        },
    ];
    let (stats, _, charts) = aggregate_profile_sessions(&tied, Utc::now(), UTC);
    assert_eq!(stats["favoriteClient"], "Zeta");
    assert_eq!(stats["favoriteDevice"], "TV");
    assert_eq!(stats["favoriteFormat"], "Movie");
    assert_eq!(stats["peakDay"], 5);
    assert_eq!(stats["peakHour"], 13);
    assert_eq!(charts["favoriteClient"], "Zeta");
}

#[tokio::test]
async fn profile_history_filters_export_telemetry_and_identity_scope() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    let jf_url = spawn_mock_jellyfin(Router::new().route(
        "/Users/{id}",
        get(|| async {
            axum::Json(json!({
                "Id": "jf-u1",
                "Name": "Alice",
                "Policy": {"EnableAllFolders": true, "IsDisabled": false}
            }))
        }),
    ))
    .await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key'),('s2','jf2','Two','http://jf2','key')"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();
    for sql in [
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','jf-u1','Alice'),('u2','s2','jf-u2','Alice'),('empty','s1','jf-empty','Empty')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","resolution","durationMs") VALUES('m1','s1','jfm1','Needle film','Movie','1080p',5400000),('m2','s2','jfm2','Private film','Movie','4K',NULL)"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
    for i in 0..55 {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt","clientName","deviceName","audioLanguage","subtitleCodec","ipAddress","bitrate") VALUES(?,'s1','u1','m1','DirectPlay',120,'2026-10-09T10:00:00Z','2026-10-09T10:02:00Z','Web','Browser','fra','srt','192.0.2.1',8000000)"#,
        )
        .bind(format!("p{i:02}"))
        .execute(pool)
        .await
        .unwrap();
    }
    for sql in [
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES('private','s2','u2','m2','DirectPlay',7200,'2026-10-09T10:00:00Z','2026-10-09T12:00:00Z')"#,
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata") VALUES('event','s1','p00','pause',1000,'{"reason":"user"}')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    let (user_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "Alice".to_owned(),
            role: "user".to_owned(),
            jellyfin_user_id: "jf-u1".to_owned(),
            auth_server_id: "s1".to_owned(),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    for qs in [
        "?page=2",
        "?query=192.0.2&client=web&audio=fra&subtitle=srt&type=Movie,Audio&resolution=1080&playMethod=directplay&dateFrom=2026-10-09&dateTo=2026-10-09&page=2",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/users/jf-u1{qs}"))
                    .header(header::COOKIE, &user_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let data = body_json(resp).await;
        assert_eq!(data["history"]["total"], 55);
        assert_eq!(data["history"]["page"], 2);
        let items = data["history"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 5);
        for item in items {
            assert_eq!(item["serverId"], "s1");
            assert_eq!(item["userId"], "u1");
            assert_eq!(item["bitrate"], 8000.0);
            assert_eq!(item["mediaDurationMs"], 5_400_000);
        }
    }

    // Export includes all 55 rows + telemetry event on p00
    let exp_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/jf-u1?export=true&sort=date_asc")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exp_resp.status(), StatusCode::OK);
    let exp_data = body_json(exp_resp).await;
    let exp_items = exp_data["history"]["items"].as_array().unwrap();
    assert_eq!(exp_items.len(), 55);
    assert_eq!(exp_items[0]["telemetryEvents"].as_array().unwrap().len(), 1);

    // Cross-server query returns 0 rows
    let priv_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/jf-u1?query=private")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(priv_resp).await["history"]["total"], 0);

    // Other profiles -> 403
    for other in ["jf-u2", "u2", "jf-empty"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/users/{other}?export=true"))
                    .header(header::COOKIE, &user_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    // Invalid date -> 400
    let bad_date = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/me?dateFrom=not-a-date")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_date.status(), StatusCode::BAD_REQUEST);

    // Admin viewing empty profile succeeds
    let (admin_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "admin".to_owned(),
            role: "super_admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
    )
    .await;
    let empty_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/users/jf-empty")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), StatusCode::OK);
}
