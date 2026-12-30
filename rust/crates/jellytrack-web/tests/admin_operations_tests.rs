//! Administrator actions that delete data, reach a media server or report its state.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Path;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::delete;
use chrono::{Duration, Utc};
use jellytrack_db::format_utc;
use serde_json::{Value, json};

use client::{CLIENT_IP, Client, admin, pluck, serve};

const DELETE_MOVIES: &str = "/api/admin/cleanup/delete-stale-movies";

/// Seeds one server that answers `DELETE /Items/{id}` with 204 for `jm-ok` only.
async fn stale_library(client: &Client) -> Arc<Mutex<Vec<String>>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&calls);
    let url = serve(Router::new().route(
        "/Items/{id}",
        delete(
            move |Path(id): Path<String>, headers: HeaderMap| async move {
                assert_eq!(headers["x-emby-token"], "key");
                let deleted = id == "jm-ok";
                log.lock().unwrap().push(id);
                if deleted {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                }
            },
        ),
    ))
    .await;
    let server = format!(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','jf','Test','{url}','key')"#
    );
    let media = format!(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","createdAt","dateAdded","size") VALUES
            ('ok','s','jm-ok','Old','Movie','2020-01-01 00:00:00','2020-01-01 00:00:00',1024),
            ('fail','s','jm-fail','Older','Movie','2020-01-01 00:00:00',NULL,1),
            ('recent','s','jm-recent','Recent','Movie','2020-01-01 00:00:00','{}',2048),
            ('series','s','jm-series','Series','Series','2020-01-01 00:00:00',NULL,4)"#,
        format_utc(Utc::now())
    );
    client.run(&[&server, &media]).await;
    calls
}

#[tokio::test]
async fn one_ineligible_movie_refuses_the_whole_deletion() {
    let client = Client::sqlite().await;
    let calls = stale_library(&client).await;

    // The date the item joined the library counts, not the date of its import.
    let (_, cleanup) = client.get(&admin(), "/api/admin/cleanup").await;
    assert_eq!(
        pluck(&cleanup["ghostMedia"], "id"),
        ["fail", "ok", "series"]
    );
    assert_eq!(cleanup["totalRecoverableSizeBytes"], 1029);
    assert_eq!(cleanup["staleMoviesRecommendation"]["count"], 2);

    for body in [
        json!({}),
        json!([]),
        json!({ "mediaIds": ["ok"], "confirmation": "WRONG" }),
        json!({ "mediaIds": ["ok", "ok"], "confirmation": "DELETE" }),
        json!({ "mediaIds": ["ok", "recent"], "confirmation": "DELETE" }),
        json!({ "mediaIds": ["ok", "series"], "confirmation": "DELETE" }),
        json!({ "mediaIds": ["ok", "missing"], "confirmation": "DELETE" }),
    ] {
        let (status, answer) = client.post(&admin(), DELETE_MOVIES, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }
    let two_objects = Body::from(r#"{"mediaIds":["ok"],"confirmation":"DELETE"}{}"#);
    let response = client
        .request(&admin(), Method::POST, DELETE_MOVIES, two_objects)
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(*calls.lock().unwrap(), Vec::<String>::new());
    assert_eq!(client.number(r#"SELECT COUNT(*) FROM "Media""#).await, 4);

    // A movie its server kept stays in the catalogue.
    let body = json!({ "mediaIds": ["ok", "fail"], "confirmation": "DELETE" });
    let (status, answer) = client.post(&admin(), DELETE_MOVIES, body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["deletedIds"], json!(["ok"]));
    assert_eq!(pluck(&answer["failed"], "id"), ["fail"]);
    assert_eq!(*calls.lock().unwrap(), ["jm-ok", "jm-fail"]);
    let kept = r#"SELECT COUNT(*) FROM "Media" WHERE "id"='fail'"#;
    assert_eq!(client.number(kept).await, 1);
    assert_eq!(client.number(r#"SELECT COUNT(*) FROM "Media""#).await, 3);
}

#[tokio::test]
async fn plugin_probe_uses_the_real_receiver() {
    let client = Client::sqlite().await;
    client
        .run(&[r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','Test','http://jellyfin')"#])
        .await;
    let (_, rotated) = client
        .post(&admin(), "/api/plugin/api-key", Value::Null)
        .await;
    let key = rotated["pluginApiKey"].as_str().unwrap();
    let probe = async |key: &str| {
        let body = json!({ "action": "force_heartbeat", "apiKey": key });
        client
            .post(&admin(), "/api/admin/plugin/health", body)
            .await
            .1
    };
    let pings = r#"SELECT COUNT(*) FROM "SystemHealthEvent" WHERE "kind"='monitor_ping'"#;

    let refused = probe("incorrect").await;
    assert_eq!(
        (&refused["ok"], &refused["status"]),
        (&json!(false), &json!(401))
    );
    assert_eq!(client.number(pings).await, 0);
    let refused_from = client
        .text(r#"SELECT "ipAddress" FROM "AdminAuditLog" WHERE "action"='plugin.events.unauthorized'"#)
        .await;
    assert_eq!(refused_from, CLIENT_IP);

    let accepted = probe(key).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(client.number(pings).await, 1);
}

/// Every screen must agree, also when the plugin is configured with a long interval.
#[tokio::test]
async fn plugin_status_follows_the_reported_interval_on_every_screen() {
    for client in Client::each_database().await {
        let ping = format!(
            r#"INSERT INTO "SystemHealthEvent"("id","source","kind","message","details","createdAt") VALUES('p','monitor','monitor_ping','ok','{{"heartbeatIntervalSeconds":3600}}','{}')"#,
            format_utc(Utc::now())
        );
        client
            .run(&[
                r#"INSERT INTO "SystemHealthState"("id") VALUES('global') ON CONFLICT DO NOTHING"#,
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#,
                &ping,
            ])
            .await;
        for (minutes, online) in [(50, true), (180, false), (-60, false)] {
            let seen = format_utc(Utc::now() - Duration::minutes(minutes));
            let sql = format!(r#"UPDATE "GlobalSettings" SET "pluginLastSeen"='{seen}'"#);
            client.run(&[&sql]).await;
            for (uri, field) in [
                ("/api/settings/jellyfin-servers", "/pluginConnected"),
                ("/api/plugin/api-key", "/isConnected"),
                ("/api/admin/security/overview", "/plugin/connected"),
                ("/api/admin/plugin/health", "/plugin/connected"),
            ] {
                let (status, answer) = client.get(&admin(), uri).await;
                assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
                let connected = answer.pointer(field);
                assert_eq!(connected, Some(&json!(online)), "{uri} {minutes} min");
            }
        }
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn health_finds_exact_orphans_shared_accounts_and_jobs_that_never_ran() {
    for client in Client::each_database().await {
        client
            .run(&[
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','One','http://one'),('s2','jf2','Two','http://two')"#,
                r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s1','ju','Alice')"#,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s1','jm','Movie','Movie')"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","ipAddress","durationWatched") VALUES('current','s1','u','m','DirectPlay','1.1.1.1',100),('old','s1','u','m','DirectPlay','2.2.2.2',100),('other-server','s2','u','m','DirectPlay',NULL,100)"#,
                r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playbackId","playMethod") VALUES('a','s1','session','u','m','current','DirectPlay')"#,
                r#"INSERT INTO "SystemHealthState"("id","sync") VALUES('global','{"lastSuccessAt":"2026-01-01T00:00:00Z"}') ON CONFLICT("id") DO UPDATE SET "sync"=excluded."sync""#,
            ])
            .await;
        let health = async || client.get(&admin(), "/api/admin/health").await.1;

        let before = health().await;
        assert_eq!(before["counts"]["openPlaybackOrphans"], 2);
        assert_eq!(
            pluck(&before["orphanPlaybacks"], "id"),
            ["old", "other-server"]
        );
        assert_eq!(pluck(&before["securityAlerts"], "id"), ["sharing_u"]);
        // Rows are created with `{}`: the missing fields are still reported.
        let never_ran = json!({ "status": "idle", "lastPollAt": null });
        assert_eq!(before["status"]["monitor"], never_ran);
        assert_eq!(before["status"]["backup"], json!({ "status": "ok" }));
        assert_eq!(
            before["status"]["sync"],
            json!({ "status": "ok", "lastSuccessAt": "2026-01-01T00:00:00Z" })
        );

        // A stream without a playback link covers its own viewer and media, never the
        // rows of another server.
        client
            .run(&[r#"UPDATE "ActiveStream" SET "playbackId"=NULL"#])
            .await;
        let after = health().await;
        assert_eq!(after["counts"]["openPlaybackOrphans"], 1);
        assert_eq!(pluck(&after["orphanPlaybacks"], "id"), ["other-server"]);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn comparison_counts_one_day_of_the_selected_servers() {
    for client in Client::each_database().await {
        let now = format_utc(Utc::now());
        let plays = format!(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod","durationWatched","startedAt") VALUES('p1','master','m1','DirectPlay',3600,'{now}'),('old','master','m1','DirectPlay',9000,'2020-01-01T00:00:00Z'),('p2','s2','m2','DirectPlay',1800,'{now}')"#
        );
        client
            .run(&[
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf-one','One','http://one'),('master','master','Duplicate primary','http://one/'),('s2','jf-two','Two','http://two')"#,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m1','master','jm1','Movie','Movie'),('m2','s2','jm2','Movie','Movie')"#,
                &plays,
            ])
            .await;
        let uri = "/api/admin/server-compare?servers=master,invalid";
        let (status, answer) = client.get(&admin(), uri).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pluck(&answer["selectableServers"], "id"), ["master", "s2"]);
        assert_eq!(answer["selectedServerIds"], json!(["master"]));
        assert_eq!(pluck(&answer["servers"], "id"), ["master"]);
        assert_eq!(answer["totals"]["plays24h"], 1);
        assert_eq!(answer["totals"]["watchHours24h"], 1.0);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn sensitive_actions_name_their_author_and_hide_secrets() {
    let client = Client::sqlite().await;
    client
        .run(&[r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','One','http://one:8096')"#])
        .await;
    let servers = "/api/settings/jellyfin-servers";
    for (method, uri, body) in [
        (Method::DELETE, "/api/logs/system", Value::Null),
        (
            Method::PATCH,
            servers,
            json!({ "id": "s1", "name": "Renamed", "apiKey": "top-secret-key" }),
        ),
        (
            Method::POST,
            "/api/settings",
            json!({ "discordWebhookUrl": "https://discord.com/api/webhooks/1/top-secret-key" }),
        ),
    ] {
        let (status, answer) = client.send(&admin(), method, uri, body).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
    }
    for action in ["logs.cleared", "server.updated", "settings.updated"] {
        let author = format!(
            r#"SELECT "actorUsername"||' '||"actorUserId"||' '||"ipAddress" FROM "AdminAuditLog" WHERE "action"='{action}'"#
        );
        assert_eq!(
            client.text(&author).await,
            format!("root local-admin {CLIENT_IP}"),
            "{action}"
        );
        let details = format!(r#"SELECT "details" FROM "AdminAuditLog" WHERE "action"='{action}'"#);
        let details = client.text(&details).await;
        assert!(!details.contains("top-secret-key"), "{action}: {details}");
    }
}

#[tokio::test]
async fn oversized_backup_gets_a_readable_refusal() {
    let client = Client::sqlite().await;
    let chunk = Bytes::from(vec![0_u8; 16 << 20]);
    let chunks = std::iter::repeat_n(Ok::<_, Infallible>(chunk), 17);
    let body = Body::from_stream(tokio_stream::iter(chunks));
    let response = client
        .request(&admin(), Method::POST, "/api/backup/import", body)
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let bytes = to_bytes(response.into_body(), 1 << 16).await.unwrap();
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["error"], "Fichier trop volumineux.");
}

#[tokio::test]
async fn session_policy_starts_on_an_empty_database_and_revokes_every_session() {
    for client in Client::each_database().await {
        let policy = "/api/admin/auth/session-policy";
        let (status, saved) = client
            .post(&admin(), policy, json!({ "rememberThirtyDays": true }))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(saved["rememberSessionsExpireAfterDays"], true);
        let (_, read) = client.get(&admin(), policy).await;
        assert_eq!(read["rememberThirtyDays"], true);

        let (status, revoked) = client
            .post(&admin(), policy, json!({ "action": "revoke_all" }))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert!(revoked["sessionsRevokedAt"].is_string());
        let sessions = r#"SELECT COUNT(*) FROM "AuthSession""#;
        assert_eq!(client.number(sessions).await, 0);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn settings_share_one_column_without_losing_each_other() {
    for client in Client::each_database().await {
        // Earlier versions could store a JSON `null`.
        client
            .run(&[r#"INSERT INTO "GlobalSettings"("id","resolutionThresholds") VALUES('global','null') ON CONFLICT("id") DO UPDATE SET "resolutionThresholds"='null'"#])
            .await;
        for body in [
            json!({ "resolutionThresholds": { "showLibraryMediaBadges": false } }),
            json!({ "ssoButtonLabel": " Connexion Authentik " }),
            json!({ "schedulerIntervals": { "backupEveryHours": 48 } }),
        ] {
            let (status, answer) = client.post(&admin(), "/api/settings", body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{body}: {answer}");
        }
        let too_long = json!({ "ssoButtonLabel": "x".repeat(81) });
        let (status, _) = client.post(&admin(), "/api/settings", too_long).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (_, settings) = client.get(&admin(), "/api/settings").await;
        assert_eq!(
            settings["resolutionThresholds"],
            json!({
                "showLibraryMediaBadges": false,
                "ssoButtonLabel": "Connexion Authentik",
                "schedulerIntervals": { "backupEveryHours": 48 },
            })
        );
        let (_, media) = client.get(&admin(), "/api/media").await;
        assert_eq!(media["showLibraryMediaBadges"], false);
        client.tdb.close().await.unwrap();
    }
}
