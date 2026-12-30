//! What a standard account may read: its own plays, on its own server, in the libraries
//! its media server allows right now.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::Path;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE};
use axum::http::{Method, StatusCode};
use axum::response::IntoResponse as _;
use axum::routing::get;
use jellytrack_auth::Principal;
use serde_json::json;

use client::{Client, admin, pluck, serve, viewer};

const ALL_FOLDERS: &str = r#"{"Id":"ju","Policy":{"EnableAllFolders":true}}"#;
const FILMS_ONLY: &str = r#"{"Id":"ju","Policy":{"EnabledFolders":["films"]}}"#;
const FOLDERS: &str = r#"[{"ItemId":"films","Name":"Films"},{"ItemId":"music","Name":"Music"}]"#;

/// Serves the account `ju` and the libraries currently stored in `answers`.
async fn permission_server(answers: Arc<Mutex<(String, String)>>) -> String {
    let folders = Arc::clone(&answers);
    serve(
        Router::new()
            .route(
                "/Users/ju",
                get(move || async move { answers.lock().unwrap().0.clone() }),
            )
            .route(
                "/Library/VirtualFolders",
                get(move || async move { folders.lock().unwrap().1.clone() }),
            ),
    )
    .await
}

async fn seed_two_servers(client: &Client, url: &str) {
    let server = format!(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','js','Server','{url}','test-key'),('other','jo','Other','http://127.0.0.1:1','test-key')"#
    );
    client
        .run(&[
            &server,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','User'),('other-user','other','ju','User')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId") VALUES('film','s','jf-film','Visible Film','Episode','Films','jf-track'),('track','s','jf-track','Secret Track','Audio','Music',NULL),('other-film','other','jf-film','Other Film','Movie','Films',NULL)"#,
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","clientName","playMethod") VALUES('allowed','s','u','film',120,'Web','DirectPlay'),('secret','s','u','track',120,'Secret Client','DirectPlay'),('foreign','other','other-user','other-film',120,'Foreign Client','DirectPlay')"#,
            r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata") VALUES('visible-event','s','allowed','pause',10,'{}'),('secret-event','s','secret','pause',10,'{"note":"Secret"}')"#,
        ])
        .await;
}

#[tokio::test]
async fn revoked_libraries_disappear_from_history_profile_and_catalogue() {
    for client in Client::each_database().await {
        let answers = Arc::new(Mutex::new((FILMS_ONLY.to_owned(), FOLDERS.to_owned())));
        let url = permission_server(Arc::clone(&answers)).await;
        seed_two_servers(&client, &url).await;
        let user = viewer("User", "s", "ju");
        // Fills the short catalogue cache: personal history must not rely on it.
        client.get(&user, "/api/media").await;

        for (case, policy, folders, visible) in [
            ("restricted", FILMS_ONLY, FOLDERS, 1),
            ("all folders", ALL_FOLDERS, FOLDERS, 2),
            (
                "revoked",
                r#"{"Id":"ju","Policy":{"EnabledFolders":[]}}"#,
                FOLDERS,
                0,
            ),
            (
                "disabled",
                r#"{"Id":"ju","Policy":{"EnableAllFolders":true,"IsDisabled":true}}"#,
                FOLDERS,
                0,
            ),
            (
                "someone else",
                r#"{"Id":"other","Policy":{"EnableAllFolders":true}}"#,
                FOLDERS,
                0,
            ),
            ("unreadable answer", "broken", FOLDERS, 0),
            (
                "name shared with a forbidden library",
                FILMS_ONLY,
                r#"[{"ItemId":"films","Name":"Films"},{"ItemId":"hidden","Name":"Films"}]"#,
                0,
            ),
        ] {
            *answers.lock().unwrap() = (policy.to_owned(), folders.to_owned());

            let (status, history) = client.get(&user, "/api/history?days=all&servers=all").await;
            assert_eq!(status, StatusCode::OK, "{case}: {history}");
            assert_eq!(history["total"], visible, "{case}");
            assert_eq!(history["items"].as_array().unwrap().len(), visible);
            let (status, profile) = client.get(&user, "/api/users/me").await;
            assert_eq!(status, StatusCode::OK, "{case}: {profile}");
            assert_eq!(profile["totalPlays"], visible, "{case}");

            client.state.clear_library_access_cache();
            let (_, catalogue) = client.get(&user, "/api/media?servers=all").await;
            assert_eq!(catalogue["total"], visible, "{case}");

            let titles = json!(pluck(&catalogue["items"], "title"));
            for answer in [&history, &profile, &titles] {
                let text = answer.to_string();
                assert!(!text.contains("Other Film"), "{case}: {text}");
                assert!(visible == 2 || !text.contains("Secret"), "{case}: {text}");
            }
        }

        // An administrator does not depend on the media server.
        let (_, history) = client.get(&admin(), "/api/history?days=all").await;
        assert_eq!(history["total"], 3);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn forbidden_media_answer_not_found_without_asking_the_server() {
    let client = Client::sqlite().await;
    let item_requests = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&item_requests);
    let url = serve(
        Router::new()
            .route("/Users/ju", get(|| async { FILMS_ONLY }))
            .route("/Library/VirtualFolders", get(|| async { FOLDERS }))
            .fallback(move || async move {
                hits.fetch_add(1, Ordering::SeqCst);
                r#"{"Overview":"Real overview","MediaSources":[{"Id":"v","Path":"/private/film.mkv"}]}"#
            }),
    )
    .await;
    seed_two_servers(&client, &url).await;
    client.run(&[r#"UPDATE "Media" SET "parentId"=NULL"#]).await;
    let user = viewer("User", "s", "ju");

    for uri in [
        "/api/media/track",
        "/api/media/track?part=overview",
        "/api/media/other-film?servers=all",
        "/api/media-metadata/track",
        "/api/media-metadata/track?part=header",
        "/api/media-metadata/film?servers=other",
        "/api/jellyfin/image?serverId=s&mediaId=jf-track",
        "/api/jellyfin/image?serverId=other&mediaId=jf-film",
    ] {
        let (status, answer) = client.get(&user, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {answer}");
        assert!(!answer.to_string().contains("Secret"), "{uri}: {answer}");
    }
    for uri in ["/api/search?q=Secret", "/api/media/collections"] {
        let (status, answer) = client.get(&user, uri).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!answer.to_string().contains("Secret"), "{uri}: {answer}");
        assert!(!answer.to_string().contains("Music"), "{uri}: {answer}");
    }
    let (status, _) = client.get(&user, "/api/media/film").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(item_requests.load(Ordering::SeqCst), 0);

    let (status, metadata) = client.get(&user, "/api/media-metadata/film").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(metadata["overview"], "Real overview");
    assert_eq!(item_requests.load(Ordering::SeqCst), 1);
    let text = metadata.to_string();
    for private in ["/private/", "test-key", "serverId", "jellyfinMediaId"] {
        assert!(!text.contains(private), "{private}: {text}");
    }
}

#[tokio::test]
async fn accounts_with_the_same_name_and_remote_id_stay_separate() {
    for client in Client::each_database().await {
        let shared = || async { r#"{"Id":"shared-id","Policy":{"EnableAllFolders":true}}"# };
        let url = serve(Router::new().route("/Users/shared-id", get(shared))).await;
        let servers = format!(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One','{url}','key'),('s2','jf2','Two','{url}','key')"#
        );
        client
            .run(&[
                &servers,
                r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','shared-id','SameName'),('u2','s2','shared-id','SameName')"#,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m1','s1','jf1','Private One','Movie'),('m2','s2','jf2','Private Two','Movie')"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES('p1','s1','u1','m1','DirectPlay',600,'2026-01-01T17:00:00Z','2026-01-01T17:10:00Z'),('p2','s2','u2','m2','DirectPlay',900,'2026-01-01T18:00:00Z','2026-01-01T18:15:00Z')"#,
                r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod") VALUES('a1','s1','session-one','u1','m1','DirectPlay'),('a2','s2','session-two','u2','m2','DirectPlay')"#,
                r#"INSERT INTO "GlobalSettings"("id","wrappedVisible","wrappedPeriodEnabled") VALUES('global',TRUE,FALSE)"#,
            ])
            .await;

        let known = viewer("SameName", "s1", "shared-id");
        for (filter, total) in [("", 1), ("&servers=s2", 0), ("&userId=u2", 0)] {
            let uri = format!("/api/history?days=all{filter}");
            let (status, history) = client.get(&known, &uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {history}");
            assert_eq!(history["total"], total, "{uri}");
            assert!(!history.to_string().contains("Private Two"), "{uri}");
        }
        for (id, want) in [
            ("u1", StatusCode::OK),
            ("shared-id", StatusCode::OK),
            ("SameName", StatusCode::OK),
            ("@me", StatusCode::OK),
            ("u2", StatusCode::FORBIDDEN),
        ] {
            for uri in [
                format!("/api/users/{id}"),
                format!("/api/users/{id}/active-stream"),
                format!("/api/wrapped/{id}?year=2026"),
            ] {
                let (status, answer) = client.get(&known, &uri).await;
                assert_eq!(status, want, "{uri}: {answer}");
                assert!(!answer.to_string().contains("session-two"), "{uri}");
                if let Some(plays) = answer.get("totalPlays") {
                    assert_eq!(*plays, 1, "{uri}");
                }
            }
        }

        // Without a server, the name and the remote ID match two accounts.
        for remote_id in ["", "shared-id"] {
            let ambiguous = viewer("SameName", "", remote_id);
            for uri in [
                "/api/history?days=all",
                "/api/users/me",
                "/api/users/me/active-stream",
                "/api/wrapped/me?year=2026",
            ] {
                let (status, _) = client.get(&ambiguous, uri).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{uri} {remote_id}");
            }
        }
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn server_filters_and_shared_works_never_mix_two_servers() {
    for client in Client::each_database().await {
        client
            .run(&[
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','ja','A','http://a'),('b','jb','B','http://b')"#,
                r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('ua','a','same-user','Alice'),('ub','b','same-user','Alice')"#,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","providerIds") VALUES('ma','a','same-media','Film','Movie','{"Imdb":"tt1"}'),('mb','b','same-media','Film','Movie','{"Imdb":"tt2"}')"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES('pa','a','ua','ma','DirectPlay',1200,'2026-01-01T10:00:00Z','2026-01-01T10:20:00Z'),('pb','b','ub','mb','DirectPlay',2400,'2026-01-01T10:00:00Z','2026-01-01T10:40:00Z')"#,
                r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod") VALUES('sa','a','same-session','ua','ma','DirectPlay'),('sb','b','same-session','ub','mb','DirectPlay')"#,
            ])
            .await;
        let admin = admin();

        for server in ["a", "b"] {
            for (uri, list) in [
                (format!("/api/users?servers={server}"), "items"),
                (format!("/api/history?days=all&servers={server}"), "items"),
                (format!("/api/streams?servers={server}"), "streams"),
                (
                    format!("/api/dashboard?timeRange=all&servers={server}"),
                    "serverActivity",
                ),
            ] {
                let (status, answer) = client.get(&admin, &uri).await;
                assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
                assert_eq!(pluck(&answer[list], "serverId"), [server], "{uri}");
            }
            let uri = format!("/api/users/same-user?serverId={server}");
            let (_, profile) = client.get(&admin, &uri).await;
            assert_eq!(profile["serverId"], server);
            assert_eq!(profile["stats"]["sessionsCount"], 1);
            // The same title and remote ID do not make the same film.
            let uri = format!("/api/media/same-media?serverId={server}");
            let (status, media) = client.get(&admin, &uri).await;
            assert_eq!(status, StatusCode::OK, "{media}");
            assert_eq!(pluck(&media["availableServers"], "serverId"), [server]);
        }
        for uri in [
            "/api/users/same-user",
            "/api/users/Alice",
            "/api/media/same-media",
        ] {
            let (status, _) = client.get(&admin, uri).await;
            assert_eq!(status, StatusCode::CONFLICT, "{uri}");
        }

        client
            .run(&[r#"UPDATE "Media" SET "providerIds"='{"Imdb":"tt1"}' WHERE "id"='mb'"#])
            .await;
        let (_, media) = client.get(&admin, "/api/media/ma").await;
        assert_eq!(pluck(&media["availableServers"], "serverId"), ["a", "b"]);
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn images_come_from_the_requested_server_and_only_for_its_viewers() {
    let client = Client::sqlite().await;
    let mut hits = Vec::new();
    for id in ["a", "b"] {
        let count = Arc::new(AtomicUsize::new(0));
        hits.push(Arc::clone(&count));
        let url = serve(Router::new().fallback(move || async move {
            count.fetch_add(1, Ordering::SeqCst);
            [
                (CONTENT_TYPE, "image/png"),
                (SET_COOKIE, "foreign=secret"),
                (CACHE_CONTROL, "public"),
            ]
            .into_response()
        }))
        .await;
        let sql = format!(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('{id}','j{id}','{id}','{url}','key')"#
        );
        client.run(&[&sql]).await;
    }
    client
        .run(&[r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','b','own','Alice')"#])
        .await;
    let count = |index: usize| hits[index].load(Ordering::SeqCst);

    // Without a known server, no other one may answer in its place.
    for route in ["image", "user-image"] {
        for server in ["", "missing"] {
            let uri = format!(
                "/api/jellyfin/{route}?id=same&userId=same&fallback=none&serverId={server}"
            );
            let (status, _) = client.get(&admin(), &uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        let uri = format!("/api/jellyfin/{route}?id=same&userId=same&serverId=b");
        let (status, _) = client.get(&admin(), &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
    }
    assert_eq!((count(0), count(1)), (0, 2));

    let alice = viewer("Alice", "b", "own");
    for uri in [
        "/api/jellyfin/user-image?serverId=b&userId=other",
        "/api/jellyfin/user-image?serverId=a&userId=own",
    ] {
        let (status, _) = client.get(&alice, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
    assert_eq!(
        (count(0), count(1)),
        (0, 2),
        "a refused avatar was requested"
    );

    let uri = "/api/jellyfin/user-image?serverId=b&userId=own";
    let response = client
        .request(&alice, Method::GET, uri, Body::empty())
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get(SET_COOKIE).is_none());
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
    assert_eq!(count(1), 3);
}

#[tokio::test]
async fn remote_sessions_are_combined_filtered_and_private() {
    for client in Client::each_database().await {
        let offline = Arc::new(AtomicBool::new(false));
        for id in ["a", "b"] {
            let offline = Arc::clone(&offline);
            let sessions = move || async move {
                if id == "b" && offline.load(Ordering::SeqCst) {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                r#"[{"Id":"same-session","UserId":"same-user","UserName":"Alice"},{"Id":"private","UserId":"other-user","UserName":"Other"}]"#
                    .into_response()
            };
            let url = serve(Router::new().route("/Sessions", get(sessions))).await;
            let sql = format!(
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('{id}','{id}','{id}','{url}','key')"#
            );
            client.run(&[&sql]).await;
        }
        client
            .run(&[r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('ua','a','same-user','Alice')"#])
            .await;
        let list = async |who: &Principal, uri: &str| {
            let (status, answer) = client.get(who, uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
            (
                pluck(&answer["items"], "serverId"),
                pluck(&answer["items"], "UserId"),
                answer["failedServers"].clone(),
            )
        };
        let uri = "/api/jellyfin/sessions";
        let on_b = "/api/jellyfin/sessions?servers=b";
        assert_eq!(list(&admin(), uri).await.0, ["a", "a", "b", "b"]);
        assert_eq!(list(&admin(), on_b).await.0, ["b", "b"]);

        let alice = viewer("Alice", "a", "same-user");
        assert_eq!(list(&alice, uri).await.1, ["same-user"]);
        assert_eq!(list(&alice, on_b).await.1, Vec::<String>::new());

        offline.store(true, Ordering::SeqCst);
        let (servers, _, failed) = list(&admin(), uri).await;
        assert_eq!(servers, ["a", "a"]);
        assert_eq!(failed, json!(["b"]));
        client.tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn stream_commands_reach_one_server_and_keep_local_state_on_failure() {
    let client = Client::sqlite().await;
    let accepted = Arc::new(AtomicBool::new(false));
    let messages = Arc::new(Mutex::new(Vec::new()));
    let (flag, log) = (Arc::clone(&accepted), Arc::clone(&messages));
    let url = serve(Router::new().route(
        "/Sessions/same/{*command}",
        axum::routing::post(move |Path(command): Path<String>, body: Body| async move {
            let body = to_bytes(body, 1 << 16).await.unwrap();
            log.lock()
                .unwrap()
                .push((command, String::from_utf8(body.to_vec()).unwrap()));
            if flag.load(Ordering::SeqCst) {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::BAD_GATEWAY
            }
        }),
    ))
    .await;
    let servers = format!(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One','{url}','key'),('s2','jf2','Two','{url}','key')"#
    );
    client
        .run(&[
            &servers,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','ju1','One'),('u2','s2','ju2','Two')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m1','s1','jm1','One','Movie'),('m2','s2','jm2','Two','Movie')"#,
            r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod") VALUES('a1','s1','same','u1','m1','DirectPlay'),('a2','s2','same','u2','m2','DirectPlay')"#,
        ])
        .await;
    let active = r#"SELECT COUNT(*) FROM "ActiveStream""#;
    let kill = "/api/jellyfin/kill-stream";
    let one = json!({ "sessionId": "same", "serverId": "s1" });

    let (status, _) = client
        .post(&admin(), kill, json!({ "sessionId": "same" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = client.post(&admin(), kill, one.clone()).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(client.number(active).await, 2);

    accepted.store(true, Ordering::SeqCst);
    let message =
        json!({ "sessionId": "same", "serverId": "s1", "text": "Hello", "timeoutMs": 30_000 });
    let (status, _) = client
        .post(&admin(), "/api/jellyfin/send-message", message)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (command, body) = messages.lock().unwrap().last().unwrap().clone();
    assert_eq!(command, "Message");
    assert!(body.contains(r#""TimeoutMs":30000"#), "{body}");

    let (status, _) = client.post(&admin(), kill, one).await;
    assert_eq!(status, StatusCode::OK);
    let left = client
        .text(r#"SELECT "serverId" FROM "ActiveStream""#)
        .await;
    assert_eq!(left, "s2");
}
