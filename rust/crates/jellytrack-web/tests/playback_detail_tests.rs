//! Details attached to a playback: live titles, telemetry window, profile filters. The same
//! remote IDs exist on a second server, whose data must never appear.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::{Value, json};

use client::{Client, admin, pluck};

const SERVERS: &str = r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','One','http://one'),('other','jf-other','Two','http://two')"#;
const USERS: &str = r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice'),('other-user','other','ju','Alice')"#;

async fn read(client: &Client, uri: &str) -> Value {
    let (status, answer) = client.get(&admin(), uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
    answer
}

#[tokio::test]
async fn live_sessions_name_the_parents_of_their_own_server() {
    for client in Client::each_database().await {
        client
            .run(&[
                SERVERS,
                USERS,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","parentId","artist","durationMs") VALUES
                    ('series','s','jseries','The Series','Series',NULL,NULL,NULL),
                    ('season','s','jseason','Season 1','Season','jseries',NULL,NULL),
                    ('ep','s','jep','Episode 1','Episode','jseason',NULL,600000),
                    ('album','s','jalbum','The Album','MusicAlbum',NULL,'Artist',NULL),
                    ('track','s','jtrack','Track','Audio','jalbum',NULL,600000),
                    ('wrong-season','other','jseason','Wrong Season','Season',NULL,NULL,NULL),
                    ('wrong-album','other','jalbum','Wrong Album','MusicAlbum',NULL,'Wrong Artist',NULL)"#,
                r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod","positionTicks") VALUES('a1','s','ep-session','u','ep','DirectPlay',3000000000),('a2','s','track-session','u','track','DirectPlay',0)"#,
            ])
            .await;
        let live = read(&client, "/api/streams?servers=s").await;
        let titles: BTreeMap<&str, (&Value, &Value)> = live["streams"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stream| {
                let id = stream["sessionId"].as_str().unwrap();
                (id, (&stream["mediaSubtitle"], &stream["progressPercent"]))
            })
            .collect();
        assert_eq!(
            titles["ep-session"],
            (&json!("The Series — Season 1"), &json!(50))
        );
        assert_eq!(titles["track-session"].0, "Artist — The Album");
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn telemetry_keeps_the_latest_events_of_the_right_server() {
    for client in Client::each_database().await {
        client
            .run(&[
                SERVERS,
                USERS,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','same-media','Film','Movie'),('empty','s','empty-media','Empty','Movie'),('other-media','other','same-media','Other Film','Movie')"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","sourceEventId","startedAt","endedAt") VALUES('open','s','u','m','DirectPlay',60,NULL,'2026-10-01T10:00:00Z',NULL),('closed','s','u','m','DirectPlay',60,'source-1','2026-10-01T09:00:00Z','2026-10-01T09:10:00Z'),('foreign','other','other-user','other-media','DirectPlay',60,NULL,'2026-10-01T08:00:00Z',NULL)"#,
                r#"WITH RECURSIVE n(x) AS (SELECT 1000 UNION ALL SELECT x+1 FROM n WHERE x<1204) INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","createdAt","metadata") SELECT 'e'||x,'s','closed','progress',x,'2026-10-01T09:05:00Z','{}' FROM n"#,
                r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","createdAt","metadata") VALUES('misplaced','other','closed','progress',9999,'2026-10-01T09:06:00Z','{}')"#,
            ])
            .await;

        for server in ["s", "jf"] {
            let uri = format!("/api/streams/telemetry?mediaId=same-media&serverId={server}");
            let sessions = read(&client, &uri).await["sessions"].clone();
            assert_eq!(pluck(&sessions, "id"), ["closed", "open"], "{server}");
            let (open, closed) = (&sessions[0], &sessions[1]);
            assert_eq!(
                (&open["endedAt"], &open["sourceEventId"]),
                (&Value::Null, &Value::Null)
            );
            assert_eq!(
                (&closed["endedAt"], &closed["sourceEventId"]),
                (&json!("2026-10-01T09:10:00Z"), &json!("source-1"))
            );
        }
        let none = read(
            &client,
            "/api/streams/telemetry?mediaId=empty-media&serverId=s",
        )
        .await;
        assert_eq!(none["sessions"], json!([]));

        // 205 events share the same second: the 200 with the last IDs are kept.
        let history = read(&client, "/api/history?days=all&servers=s").await;
        let items = history["items"].as_array().unwrap();
        let closed = items.iter().find(|item| item["id"] == "closed").unwrap();
        let mut positions: Vec<i64> = closed["telemetryEvents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["positionMs"].as_i64().unwrap())
            .collect();
        positions.sort_unstable();
        assert_eq!(positions, (1005..=1204).collect::<Vec<i64>>());
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn profile_filters_offer_every_value_of_this_account_only() {
    for client in Client::each_database().await {
        client
            .run(&[
                SERVERS,
                USERS,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","resolution") VALUES('m','s','m','Film','Movie','1080p'),('audio','s','a','Music','Audio',NULL),('private','other','p','Private','Book','4K')"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec","durationWatched") VALUES('one','s','u','m','DirectPlay','Web','fra','aac','eng','srt',60),('again','s','u','m','DirectPlay','Web','fra','aac','eng','srt',60),('two','s','u','audio','Transcode','App','eng','flac',NULL,NULL,60),('private','other','other-user','private','Download','Secret','deu','private','private','private',60)"#,
            ])
            .await;
        // The page shown is filtered, the choices are not.
        let profile = read(&client, "/api/users/u?type=Movie&limit=1").await;
        assert_eq!(profile["history"]["total"], 2);
        assert_eq!(
            profile["history"]["filters"],
            json!({
                "clients": ["App", "Web"],
                "audio": ["aac", "eng", "flac", "fra"],
                "subtitles": ["eng", "srt"],
                "resolutions": ["1080p"],
                "types": ["Audio", "Movie"],
                "playMethods": ["DirectPlay", "Transcode"],
            })
        );
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn excluded_libraries_never_hide_media_without_a_library() {
    let client = Client::sqlite().await;
    client
        .run(&[
            SERVERS,
            USERS,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES('a','s','a','A','Movie','Movies'),('b','s','b','B','Movie',NULL),('c','s','c','C','Movie','Kids')"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") SELECT 'p-'||"id",'s','u',"id",'DirectPlay',60 FROM "Media""#,
            r#"INSERT INTO "GlobalSettings"("id") VALUES('global')"#,
        ])
        .await;
    let uri = "/api/history?days=all";
    for (excluded, shown) in [
        ("[]", vec!["p-a", "p-b", "p-c"]),
        (r#"["Kids"]"#, vec!["p-a", "p-b"]),
        (r#"["Movies","Kids",null]"#, vec!["p-b"]),
    ] {
        let sql = format!(r#"UPDATE "GlobalSettings" SET "excludedLibraries"='{excluded}'"#);
        client.run(&[&sql]).await;
        let history = read(&client, uri).await;
        assert_eq!(pluck(&history["items"], "id"), shown, "{excluded}");
    }
    // An unreadable list must not show what it was meant to hide.
    client
        .run(&[r#"UPDATE "GlobalSettings" SET "excludedLibraries"='malformed'"#])
        .await;
    let (status, _) = client.get(&admin(), uri).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}
