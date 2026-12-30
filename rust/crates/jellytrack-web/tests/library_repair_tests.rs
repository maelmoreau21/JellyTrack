//! Library repair and unassigned cleanup: both rewrite or delete history, so each one
//! must first leave a readable backup, and stop at the slightest doubt.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, body::Body};
use jellytrack_backup::decrypt_backup_bytes;
use jellytrack_db::TestDatabase;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

use client::{BACKUP_KEY, Client, admin, empty_directory, serve, with_environment};

const REPAIR: &str = "/api/admin/repair-library-names";
const CLEANUP: &str = "/api/admin/cleanup-unassigned-history";

/// Serves a media server whose libraries are `(id, name, items)`.
async fn library_server(id: &str, libraries: Value) -> String {
    let (id, libraries) = (id.to_owned(), Arc::new(libraries));
    let folders: Vec<Value> = libraries
        .as_array()
        .unwrap()
        .iter()
        .map(|library| json!({ "ItemId": library[0], "Name": library[1] }))
        .collect();
    let items = move |Query(query): Query<Vec<(String, String)>>| async move {
        let value = |name: &str| {
            let found = query.iter().find(|(key, _)| key == name);
            found.map_or_default(|(_, value)| value.clone())
        };
        assert_eq!(value("Recursive"), "true", "nested media not requested");
        assert!(value("Fields").contains("ProviderIds"));
        let parent = value("ParentId");
        let library = libraries.as_array().unwrap().iter();
        let items = library.clone().find(|library| library[0] == parent);
        let items = items.map(|library| library[2].clone()).unwrap();
        let count = items.as_array().unwrap().len();
        Json(json!({ "Items": items, "TotalRecordCount": count }))
    };
    serve(
        Router::new()
            .route(
                "/System/Info",
                get(move || async move { Json(json!({ "Id": id })) }),
            )
            .route(
                "/Library/VirtualFolders",
                get(move || async move { Json(folders) }),
            )
            .route("/Items", get(items)),
    )
    .await
}

fn in_backup_directory(test: &str) -> Option<std::path::PathBuf> {
    if std::env::var_os("BACKUP_DIR").is_none() {
        let directory = empty_directory(test);
        let backups = directory.join("backups");
        std::fs::create_dir(&backups).unwrap();
        let variables = [
            ("BACKUP_DIR", backups.to_str().unwrap()),
            ("BACKUP_ENCRYPTION_KEY", BACKUP_KEY),
        ];
        assert!(!with_environment(test, &variables));
        std::fs::remove_dir_all(&directory).unwrap();
        return None;
    }
    std::env::var_os("BACKUP_DIR").map(Into::into)
}

/// The snapshot of an in-memory database would also stay in memory.
async fn client_on_file() -> Client {
    Client::on(TestDatabase::sqlite_temp().await.unwrap())
}

fn file_names(directory: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(directory).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Opens the database copy stored in an encrypted backup.
async fn open_backup(directory: &Path, name: &str) -> SqlitePool {
    let plain = decrypt_backup_bytes(&std::fs::read(directory.join(name)).unwrap()).unwrap();
    let copy = directory.with_file_name("copy.sqlite");
    std::fs::write(&copy, plain).unwrap();
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(copy))
        .await
        .unwrap()
}

#[tokio::test]
async fn repair_follows_jellyfin_after_a_verified_backup() {
    let test = "repair_follows_jellyfin_after_a_verified_backup";
    let Some(directory) = in_backup_directory(test) else {
        return;
    };
    let client = client_on_file().await;
    let video = |width: u32, height: u32| json!([{ "MediaStreams": [{ "Type": "Video", "Width": width, "Height": height }] }]);
    let url = library_server(
        "ja",
        json!([
            ["films", "Films", [
                { "Id": "movie", "Type": "Movie", "MediaSources": video(1920, 1080) },
                { "Id": "known", "Type": "Movie", "MediaSources": video(3840, 2160) },
                { "Id": "new-id", "Type": "Movie", "ProviderIds": { "Tmdb": "123" }, "MediaSources": video(3840, 2160) },
                { "Id": "both", "Type": "Movie" },
            ]],
            ["kids", "Enfants", [{ "Id": "kid", "Type": "Movie" }, { "Id": "both", "Type": "Movie" }]],
            ["tv", "Séries", [{ "Id": "episode", "Type": "Episode" }]],
        ]),
    )
    .await;
    // The second server has no media: it is never contacted.
    let servers = format!(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('a','ja','A','{url}','key'),('b','jb','B','http://127.0.0.1:1','key')"#
    );
    client
        .run(&[
            &servers,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','a','ju','User')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","resolution","providerIds") VALUES
                ('m','a','movie','Film','Movie','movies','Unknown','{}'),
                ('known','a','known','Connu','Movie','Films','720p','{}'),
                ('k','a','kid','Enfant','Movie',NULL,NULL,'{}'),
                ('e','a','episode','Episode','Episode','tvshows',NULL,'{}'),
                ('moved','a','old-id','Déplacé','Movie',NULL,NULL,'{"Tmdb":"123"}'),
                ('both','a','both','Partagé','Movie',NULL,NULL,'{}'),
                ('missing','a','gone','Ancien','Movie',NULL,NULL,'{}')"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","playMethod") VALUES('p','a','u','e',120,'DirectPlay')"#,
        ])
        .await;

    let (status, answer) = client.post(&admin(), REPAIR, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["repaired"], 4);
    assert_eq!(answer["resolutionsRepaired"], 1);
    assert_eq!(
        client::pluck(&answer["unresolvedSamples"], "remoteId"),
        ["both", "gone"]
    );
    for (id, library, resolution) in [
        ("m", "Films", "1080p"),
        ("known", "Films", "720p"),
        ("k", "Enfants", ""),
        ("e", "Séries", ""),
        // Found through its Tmdb ID: that other file's resolution is not its own.
        ("moved", "Films", ""),
        ("both", "", ""),
        ("missing", "", ""),
    ] {
        let column = |name: &str| format!(r#"SELECT "{name}" FROM "Media" WHERE "id"='{id}'"#);
        assert_eq!(client.text(&column("libraryName")).await, library, "{id}");
        assert_eq!(client.text(&column("resolution")).await, resolution, "{id}");
    }
    let history = r#"SELECT "durationWatched" FROM "PlaybackHistory" WHERE "mediaId"='e'"#;
    assert_eq!(client.number(history).await, 120);

    // The backup is the only file left, holds the previous names, and can be downloaded.
    let name = answer["backup"].as_str().unwrap();
    assert_eq!(file_names(&directory), [name]);
    let before = open_backup(&directory, name).await;
    let library: String = sqlx::query_scalar(r#"SELECT "libraryName" FROM "Media" WHERE "id"='m'"#)
        .fetch_one(&before)
        .await
        .unwrap();
    assert_eq!(library, "movies");
    let uri = answer["backupURL"].as_str().unwrap();
    let download = client
        .request(&admin(), axum::http::Method::GET, uri, Body::empty())
        .await;
    assert_eq!(download.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(download.into_body(), 64 << 20)
        .await
        .unwrap();
    assert_eq!(bytes, std::fs::read(directory.join(name)).unwrap());

    let (_, again) = client.post(&admin(), REPAIR, json!({})).await;
    assert_eq!(again["repaired"], 0, "{again}");
    assert_eq!(file_names(&directory).len(), 1);
}

#[tokio::test]
async fn repair_replaces_only_placeholder_server_identities() {
    const SERVER: &str = "edd627c3-76f2-402b-b03c-d2e31e574198";
    const REPORTED: &str = "1866d4f56378459384d54b130423a9e8";
    let test = "repair_replaces_only_placeholder_server_identities";
    let Some(directory) = in_backup_directory(test) else {
        return;
    };
    // (stored identity, item the server reports, already configured, identity afterwards)
    for (stored, item, configured, expected) in [
        (SERVER, "movie", false, Some(REPORTED)),
        ("imported-server-1", "movie", false, Some(REPORTED)),
        ("", "movie", false, Some(REPORTED)),
        // Issued plugin keys depend on these aliases.
        (
            "srv:jellyfin_8096",
            "movie",
            false,
            Some("srv:jellyfin_8096"),
        ),
        ("master", "movie", false, Some("master")),
        (
            " 1866D4F5-6378-4593-84D5-4B130423A9E8 ",
            "movie",
            false,
            Some(" 1866D4F5-6378-4593-84D5-4B130423A9E8 "),
        ),
        ("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "movie", false, None),
        // Nothing proves that the placeholder is this server.
        (SERVER, "other", false, None),
        (SERVER, "movie", true, None),
        ("srv:jellyfin_8096", "movie", true, None),
    ] {
        for file in file_names(&directory) {
            std::fs::remove_file(directory.join(file)).unwrap();
        }
        let client = client_on_file().await;
        let url = library_server(REPORTED, json!([["lib", "Films", [{ "Id": item }]]])).await;
        let server = format!(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('{SERVER}','{stored}','A','{url}','key')"#
        );
        let media = format!(
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES('m','{SERVER}','movie','Film','Movie','movies')"#
        );
        client.run(&[&server, &media]).await;
        if configured {
            let other = format!(
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('another','{REPORTED}','Another','{url}')"#
            );
            client.run(&[&other]).await;
        }

        let case = format!("{stored:?} {item} {configured}");
        let (status, answer) = client.post(&admin(), REPAIR, json!({})).await;
        let identity = format!(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id"='{SERVER}'"#);
        let identity = client.text(&identity).await;
        let library = client.text(r#"SELECT "libraryName" FROM "Media""#).await;
        if let Some(expected) = expected {
            assert_eq!(status, StatusCode::OK, "{case}: {answer}");
            assert_eq!((&*identity, &*library), (expected, "Films"), "{case}");
            let before = open_backup(&directory, answer["backup"].as_str().unwrap()).await;
            let saved: String = sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
                .fetch_one(&before)
                .await
                .unwrap();
            assert_eq!(saved, stored);
        } else {
            assert_eq!(status, StatusCode::BAD_GATEWAY, "{case}: {answer}");
            assert_eq!((&*identity, &*library), (stored, "movies"), "{case}");
            assert_eq!(file_names(&directory), Vec::<String>::new(), "{case}");
        }
    }
}

#[tokio::test]
async fn repair_refuses_a_second_run_and_an_unreachable_server() {
    let client = Client::sqlite().await;
    client
        .run(&[
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('a','ja','A','http://127.0.0.1:1','key')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES('m','a','movie','Film','Movie','movies')"#,
        ])
        .await;
    let running = client.state.library_repair_lock.try_lock().unwrap();
    for uri in [REPAIR, CLEANUP] {
        let (status, _) = client.post(&admin(), uri, json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}");
    }
    drop(running);
    let (status, _) = client.post(&admin(), REPAIR, json!({})).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let library = client.text(r#"SELECT "libraryName" FROM "Media""#).await;
    assert_eq!(library, "movies");
}

#[tokio::test]
async fn cleanup_deletes_only_the_previewed_media_after_a_backup() {
    let test = "cleanup_deletes_only_the_previewed_media_after_a_backup";
    let Some(directory) = in_backup_directory(test) else {
        return;
    };
    // The media server is offline: the cleanup only reads the local database.
    let client = client_on_file().await;
    client
        .run(&[
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('a','ja','A','http://127.0.0.1:1','key')"#,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','a','ju','User')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId","resolution") VALUES
                ('bad','a','gone','No library','Movie',NULL,NULL,NULL),
                ('no-res','a','old','No resolution','Movie','Films',NULL,'Unknown'),
                ('old-series','a','old-series','Broken series','Series',NULL,NULL,NULL),
                ('old-episode','a','old-episode','Broken episode','Episode',NULL,'old-series',NULL),
                ('known','a','known','Known','Movie','Films',NULL,'720p'),
                ('song','a','song','Song','Audio','Music',NULL,NULL),
                ('active','a','active','Playing now','Movie',NULL,NULL,NULL),
                ('parent','a','parent','Parent of a kept child','Series',NULL,NULL,NULL),
                ('child','a','child','Child','Episode','Films','parent','720p')"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") VALUES('bad-play','a','u','bad','DirectPlay',120),('good-play','a','u','known','DirectPlay',240)"#,
            r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('bad-event','a','bad-play','PlaybackStop',120000),('good-event','a','good-play','PlaybackStop',240000)"#,
            r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod") VALUES('stream','a','session','u','active','DirectPlay')"#,
        ])
        .await;
    let media = r#"SELECT COUNT(*) FROM "Media""#;
    let preview = async || {
        let (status, answer) = client.post(&admin(), CLEANUP, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["preview"].clone()
    };
    let apply = async |token: &Value| {
        let body = json!({ "apply": true, "token": token });
        client.post(&admin(), CLEANUP, body).await
    };

    let first = preview().await;
    assert_eq!(first["media"], 4, "{first}");
    assert_eq!(
        (&first["history"], &first["telemetry"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(client.number(media).await, 9);

    // Anything that changed since the preview must be reviewed again.
    for change in [
        r#"UPDATE "Media" SET "resolution"='1080p' WHERE "id"='no-res'"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod") VALUES('new','a','u','bad','DirectPlay')"#,
    ] {
        let token = preview().await["token"].clone();
        client.run(&[change]).await;
        let (status, _) = apply(&token).await;
        assert_eq!(status, StatusCode::CONFLICT, "{change}");
    }
    assert_eq!(client.number(media).await, 9);
    assert_eq!(file_names(&directory), Vec::<String>::new());

    let reviewed = preview().await;
    assert_eq!(
        (&reviewed["media"], &reviewed["history"]),
        (&json!(3), &json!(2))
    );
    let (status, answer) = apply(&reviewed["token"]).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["deleted"]["media"], 3);
    for (table, left) in [
        ("Media", 6),
        ("PlaybackHistory", 1),
        ("TelemetryEvent", 1),
        ("ActiveStream", 1),
        ("User", 1),
        ("Server", 1),
    ] {
        let sql = format!(r#"SELECT COUNT(*) FROM "{table}""#);
        assert_eq!(client.number(&sql).await, left, "{table}");
    }
    let before = open_backup(&directory, answer["backup"].as_str().unwrap()).await;
    let saved: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "id" IN ('bad-play','new')"#,
    )
    .fetch_one(&before)
    .await
    .unwrap();
    assert_eq!(saved, 2);
    assert_eq!(preview().await["media"], 0);
}
