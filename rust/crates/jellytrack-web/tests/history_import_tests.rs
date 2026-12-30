//! Importing the history of another tool adds what is missing, once, on both databases.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use axum::body::{Body, to_bytes};
use axum::http::{Method, StatusCode};
use jellytrack_auth::Principal;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use client::{Client, admin, viewer};

const USER: &str = "aaaaaaaabbbbccccddddeeeeeeeeeeee";
const FILM: &str = "11111111111111111111111111111111";
const EPISODE: &str = "22222222222222222222222222222222";
const SERIES: &str = "33333333333333333333333333333333";
const HIDDEN: &str = "44444444444444444444444444444444";
const GONE: &str = "55555555555555555555555555555555";

async fn seed(client: &Client) {
    // The catalogue spells identifiers with dashes, the other tools without.
    client
        .run(&[
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s'),('other','jo','O','http://o')"#,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','Alice')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES
                ('film','s','11111111-1111-1111-1111-111111111111','Film','Movie','Films'),
                ('episode','s','22222222-2222-2222-2222-222222222222','Episode','Episode','Series'),
                ('hidden','s','44444444-4444-4444-4444-444444444444','Hidden','Movie','Private')"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES('live','s','u','film','DirectPlay',3600,'2026-03-01T20:00:04Z','2026-03-01T21:00:09Z')"#,
        ])
        .await;
    let excluded = if client.tdb.db().is_postgres() {
        "ARRAY['Private']"
    } else {
        r#"'["Private"]'"#
    };
    client
        .run(&[&format!(
            r#"INSERT INTO "GlobalSettings"("id","excludedLibraries") VALUES('global',{excluded}) ON CONFLICT("id") DO UPDATE SET "excludedLibraries"=excluded."excludedLibraries""#
        )])
        .await;
}

async fn upload(
    client: &Client,
    who: &Principal,
    options: &str,
    file: impl Into<Body>,
) -> (StatusCode, Value) {
    let uri = format!("/api/backup/import-history?{options}");
    let response = client.request(who, Method::POST, &uri, file.into()).await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    (status, body)
}

fn counts(body: &Value) -> [i64; 7] {
    [
        "total",
        "imported",
        "duplicates",
        "unknownUsers",
        "missingTitles",
        "excluded",
        "invalid",
    ]
    .map(|name| body["report"][name].as_i64().unwrap())
}

const PLAYS: &str = r#"SELECT CAST(COUNT(*) AS BIGINT) FROM "PlaybackHistory""#;

fn plugin_rows() -> Vec<[String; 9]> {
    let row = |date: &str, user: &str, item: &str, kind: &str, method: &str, seconds: &str| {
        [
            date,
            user,
            item,
            kind,
            "Old title",
            method,
            "Web",
            "Firefox",
            seconds,
        ]
        .map(str::to_owned)
    };
    vec![
        // JellyTrack saw this one too, four seconds later.
        row(
            "2026-03-01 20:00:00.1234567",
            USER,
            FILM,
            "Movie",
            "DirectPlay",
            "3600",
        ),
        row(
            "2026-02-01 20:00:00",
            USER,
            FILM,
            "Movie",
            "Transcode (v:direct a:aac)",
            "1800",
        ),
        row(
            "2026-02-02 20:00:00",
            USER,
            GONE,
            "Movie",
            "DirectPlay",
            "600",
        ),
        row(
            "2026-02-03 20:00:00",
            USER,
            HIDDEN,
            "Movie",
            "DirectPlay",
            "600",
        ),
        row(
            "2026-02-04 20:00:00",
            SERIES,
            FILM,
            "Movie",
            "DirectPlay",
            "600",
        ),
        row(
            "2026-02-05 20:00:00",
            USER,
            FILM,
            "Movie",
            "DirectPlay",
            "0",
        ),
    ]
}

#[tokio::test]
async fn a_plugin_backup_is_previewed_then_added_once() {
    let tsv = plugin_rows()
        .iter()
        .map(|row| row.join("\t"))
        .collect::<Vec<_>>()
        .join("\r\n");
    for client in Client::each_database().await {
        seed(&client).await;
        let who = admin();
        let send = |options| upload(&client, &who, options, tsv.clone());

        let (status, preview) = send("serverId=s&dryRun=true").await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["report"]["source"], "playbackReporting");
        assert_eq!(counts(&preview), [6, 1, 1, 1, 1, 1, 1]);
        assert_eq!(client.number(PLAYS).await, 1);

        let (_, done) = send("serverId=s").await;
        assert_eq!(counts(&done), counts(&preview));
        assert_eq!(done["report"]["first"], "2026-02-01T20:00:00Z");
        assert_eq!(
            client
                .text(r#"SELECT "mediaId" || '|' || "userId" || '|' || "playMethod" || '|' || "clientName" || '|' || "durationWatched" FROM "PlaybackHistory" WHERE "id"<>'live'"#)
                .await,
            "film|u|Transcode|Web|1800"
        );

        // The same file again adds only the title that was left out.
        let (_, again) = send("serverId=s&keepMissing=true").await;
        assert_eq!(counts(&again), [6, 1, 2, 1, 0, 1, 1]);
        assert_eq!(
            client
                .text(&format!(r#"SELECT "title" || '|' || "type" || '|' || "isAvailable" FROM "Media" WHERE REPLACE("jellyfinMediaId",'-','')='{GONE}'"#))
                .await,
            "Old title|Movie|0"
        );
        let (_, last) = send("serverId=s&keepMissing=true").await;
        assert_eq!(counts(&last)[1], 0);
        assert_eq!(client.number(PLAYS).await, 3);
        assert_eq!(
            client
                .number(r#"SELECT CAST(COUNT(*) AS BIGINT) FROM "AdminAuditLog" WHERE "action"='history.import'"#)
                .await,
            3
        );

        // Undoing leaves what JellyTrack recorded itself, and no trace of the lost title.
        let uri = "/api/backup/import-history?serverId=s";
        assert_eq!(client.get(&who, uri).await.1["imported"], 2);
        let (status, undone) = client.send(&who, Method::DELETE, uri, Value::Null).await;
        assert_eq!((status, &undone["removed"]), (StatusCode::OK, &json!(2)));
        assert_eq!(client.number(PLAYS).await, 1);
        assert_eq!(
            client
                .number(r#"SELECT CAST(COUNT(*) AS BIGINT) FROM "Media""#)
                .await,
            3
        );
        send("serverId=s&keepMissing=true").await;
        assert_eq!(client.number(PLAYS).await, 3);

        // Accounts and titles belong to one server.
        let (_, elsewhere) = send("serverId=other&dryRun=true").await;
        assert_eq!(counts(&elsewhere)[3], 5);

        let (_, history) = client.get(&admin(), "/api/history?days=all").await;
        assert!(history.to_string().contains("Old title"), "{history}");
    }
}

#[tokio::test]
async fn the_plugin_database_is_read_like_its_backup() {
    let directory = client::empty_directory("history-import");
    let path = directory.join("playback_reporting.db");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::query("create table PlaybackActivity (DateCreated DATETIME NOT NULL, UserId TEXT, ItemId TEXT, ItemType TEXT, ItemName TEXT, PlaybackMethod TEXT, ClientName TEXT, DeviceName TEXT, PlayDuration INT)")
        .execute(&pool).await.unwrap();
    for row in plugin_rows() {
        let mut query = sqlx::query("insert into PlaybackActivity values (?,?,?,?,?,?,?,?,?)");
        for value in row {
            query = query.bind(value);
        }
        query.execute(&pool).await.unwrap();
    }
    pool.close().await;
    let file = std::fs::read(&path).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();

    let client = Client::sqlite().await;
    seed(&client).await;
    let (status, body) = upload(&client, &admin(), "serverId=s", file).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(counts(&body), [6, 1, 1, 1, 1, 1, 1]);
}

/// Jellystat dates a playback by its end, and an episode by its series.
fn jellystat_tables() -> [(&'static str, Value); 4] {
    [
        ("jf_libraries", json!([{ "Id": "ignored" }])),
        (
            "jf_library_items",
            json!([{ "Id": GONE, "Type": "Movie", "Name": "Gone" }]),
        ),
        (
            "jf_playback_activity",
            json!([
                { "Id": "1", "UserId": USER, "NowPlayingItemId": SERIES, "EpisodeId": EPISODE, "NowPlayingItemName": "Pilot", "PlaybackDuration": "1200", "PlayMethod": "DirectStream", "Client": "TV", "DeviceName": "Shield", "ActivityDateInserted": "2026-02-10T21:00:00.000Z", "imported": false, "MediaStreams": [{ "Type": "Video" }] },
                { "Id": "2", "UserId": USER, "NowPlayingItemId": FILM, "EpisodeId": null, "NowPlayingItemName": "Film", "PlaybackDuration": 3600, "ActivityDateInserted": "2026-03-01T21:00:06.000Z", "imported": false },
                { "Id": "3", "UserId": USER, "NowPlayingItemId": GONE, "EpisodeId": null, "NowPlayingItemName": "Gone", "PlaybackDuration": 600, "ActivityDateInserted": "2026-02-11T21:00:00.000Z", "imported": true },
            ]),
        ),
        (
            "jf_playback_reporting_plugin_data",
            json!([{ "rowid": "3", "DateCreated": "2026-02-11T21:00:00.000Z", "UserId": USER, "ItemId": GONE, "ItemType": "Movie", "ItemName": "Gone", "PlaybackMethod": "DirectPlay", "ClientName": "Web", "DeviceName": "Firefox", "PlayDuration": 600 }]),
        ),
    ]
}

#[tokio::test]
async fn both_jellystat_backup_formats_give_the_same_history() {
    let tables = jellystat_tables();
    let array = Value::from(
        tables
            .iter()
            .map(|(name, rows)| json!({ (*name): rows }))
            .collect::<Vec<_>>(),
    )
    .to_string();
    let mut lines = Vec::new();
    for (name, rows) in &tables {
        lines.push(json!({ "type": "table", "table": name }).to_string());
        for row in rows.as_array().unwrap() {
            lines.push(json!({ "type": "row", "table": name, "data": row }).to_string());
        }
    }
    for file in [array, lines.join("\n")] {
        for client in Client::each_database().await {
            seed(&client).await;
            let (status, body) = upload(
                &client,
                &admin(),
                "serverId=s&keepMissing=true",
                file.clone(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["report"]["source"], "jellystat");
            // The film was seen live, and the copied row is the third activity again.
            assert_eq!(counts(&body), [4, 2, 2, 0, 0, 0, 0]);
            assert_eq!(body["report"]["first"], "2026-02-10T20:40:00Z");
            assert_eq!(body["report"]["last"], "2026-02-11T21:00:00Z");
            assert_eq!(
                client
                    .text(r#"SELECT "playMethod" || '|' || "deviceName" FROM "PlaybackHistory" WHERE "mediaId"='episode'"#)
                    .await,
                "DirectStream|Shield"
            );
        }
    }
}

#[tokio::test]
async fn other_files_and_other_people_are_refused() {
    let client = Client::sqlite().await;
    seed(&client).await;
    for file in [
        "",
        "hello\nworld",
        "[1,2]",
        "{\"type\":",
        "SQLite format 3\0broken",
    ] {
        let (status, _) = upload(&client, &admin(), "serverId=s", file).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{file:?}");
    }
    let (status, _) = upload(&client, &admin(), "", "x").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = upload(&client, &viewer("Alice", "s", USER), "serverId=s", "x").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(client.number(PLAYS).await, 1);
}
