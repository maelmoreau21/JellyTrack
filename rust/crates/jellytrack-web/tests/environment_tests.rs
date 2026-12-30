//! Behaviour that depends on environment variables; each test runs in its own process.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use axum::body::{Body, to_bytes};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use client::{Client, admin, empty_directory, pluck, with_environment};

/// Posts to the public webhook, without any session.
async fn webhook(client: &Client, content_type: &str, body: &str) -> (StatusCode, String) {
    let request = Request::post("/api/webhook/jellyfin")
        .header(CONTENT_TYPE, content_type)
        .body(Body::from(body.to_owned()))
        .unwrap();
    let response = client.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn webhook_only_accepts_the_allowed_jellyfin_hosts() {
    let test = "webhook_only_accepts_the_allowed_jellyfin_hosts";
    let variables = [
        ("ALLOWED_JELLYFIN_HOSTS", "other.local, JF.local"),
        ("JELLYFIN_URL", "http://ignored.local:8096"),
    ];
    if !with_environment(test, &variables) {
        return;
    }
    let client = Client::sqlite().await;
    let json = "application/json; charset=utf-8";
    let event = |url: &str| format!(r#"{{"serverUrl":"{url}","event":"Heartbeat"}}"#);
    for (content_type, body, want) in [
        (
            "text/plain",
            event("http://jf.local"),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (json, "[]".to_owned(), StatusCode::BAD_REQUEST),
        (json, "{}".to_owned(), StatusCode::FORBIDDEN),
        (json, event("http://evil.example"), StatusCode::FORBIDDEN),
        (
            json,
            event("http://ignored.local:8096"),
            StatusCode::FORBIDDEN,
        ),
        (
            json,
            " ".repeat((1 << 20) + 1),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        // Forwarded to the plugin receiver, which requires a key.
        (
            json,
            event("http://jf.local:8096"),
            StatusCode::UNAUTHORIZED,
        ),
        (
            json,
            r#"{"Server":{"Url":"http://jf.local"},"event":"Heartbeat"}"#.to_owned(),
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let (status, answer) = webhook(&client, content_type, &body).await;
        let start: String = body.chars().take(60).collect();
        assert_eq!(status, want, "{start}: {answer}");
    }
}

#[tokio::test]
async fn webhook_falls_back_to_the_jellyfin_address_or_stays_closed() {
    let test = "webhook_falls_back_to_the_jellyfin_address_or_stays_closed";
    let body = r#"{"serverUrl":"http://jf-url.internal:8096"}"#;
    if std::env::var_os("JELLYTRACK_TEST_CHILD").is_none() {
        for url in ["http://jf-url.internal:8096", ""] {
            let variables = [("ALLOWED_JELLYFIN_HOSTS", " "), ("JELLYFIN_URL", url)];
            assert!(!with_environment(test, &variables));
        }
        return;
    }
    let client = Client::sqlite().await;
    let want = if std::env::var("JELLYFIN_URL").unwrap().is_empty() {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::UNAUTHORIZED
    };
    let (status, answer) = webhook(&client, "application/json", body).await;
    assert_eq!(status, want, "{answer}");
}

#[tokio::test]
async fn log_files_are_listed_downloaded_and_deleted_safely() {
    let test = "log_files_are_listed_downloaded_and_deleted_safely";
    let Some(directory) = std::env::var_os("LOG_DIR") else {
        let directory = empty_directory("log-files");
        let variables = [("LOG_DIR", directory.to_str().unwrap())];
        assert!(!with_environment(test, &variables));
        std::fs::remove_dir_all(&directory).unwrap();
        return;
    };
    let directory = std::path::PathBuf::from(directory);
    for (name, content) in [
        ("jellytrack.log", "one\ntwo\n"),
        ("archive.log", "last line"),
        ("ignored.txt", "private"),
    ] {
        std::fs::write(directory.join(name), content).unwrap();
    }
    let client = Client::sqlite().await;
    client
        .run(&[r#"INSERT INTO "GlobalSettings"("id","resolutionThresholds") VALUES('global','{"schedulerIntervals":{"logRetentionDays":7}}')"#])
        .await;
    let logs = "/api/logs/system";

    let (_, listed) = client.get(&admin(), logs).await;
    let files: Vec<(&str, i64)> = listed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["filename"].as_str().unwrap(),
                file["lineCount"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(files, [("jellytrack.log", 2), ("archive.log", 1)]);
    assert_eq!(
        (&listed["retentionDays"], &listed["totalSizeBytes"]),
        (&json!(7), &json!(17))
    );

    for (query, want) in [
        ("", Some("one\ntwo\n")),
        ("?file=archive.log", Some("last line")),
        ("?file=missing.log", None),
        ("?file=..%2Fjellytrack.log", None),
        ("?file=ignored.txt", None),
    ] {
        let uri = format!("/api/logs/system/download{query}");
        let response = client
            .request(&admin(), Method::GET, &uri, Body::empty())
            .await;
        let headers = response.headers().clone();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let Some(want) = want else {
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            continue;
        };
        assert_eq!(bytes, want.as_bytes(), "{uri}");
        assert_eq!(headers[CONTENT_LENGTH], want.len().to_string());
        assert_eq!(headers[CONTENT_TYPE], "text/plain; charset=utf-8");
        assert!(headers.contains_key(CONTENT_DISPOSITION));
    }

    let remove = async |query: &str| {
        let uri = format!("{logs}{query}");
        client
            .send(&admin(), Method::DELETE, &uri, Value::Null)
            .await
            .0
    };
    for refused in [
        "?file=jellytrack.log",
        "?file=missing.log",
        "?file=..%2Fjellytrack.log",
    ] {
        assert_eq!(remove(refused).await, StatusCode::BAD_REQUEST, "{refused}");
    }
    assert_eq!(remove("?file=archive.log").await, StatusCode::OK);
    assert!(!directory.join("archive.log").exists());
    assert_eq!(remove("").await, StatusCode::OK);
    assert_eq!(
        std::fs::read(directory.join("jellytrack.log")).unwrap(),
        b""
    );
    assert!(directory.join("ignored.txt").exists());
}

/// Days, hours and months are those of the people, not UTC ones.
#[tokio::test]
async fn history_and_dashboard_follow_the_configured_timezone() {
    let test = "history_and_dashboard_follow_the_configured_timezone";
    if !with_environment(test, &[("TZ", "Europe/Paris")]) {
        return;
    }
    for client in Client::each_database().await {
        client
            .run(&[
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
                r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')"#,
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","parentId") VALUES('e1','s','j1','One','Episode',3600000,'season'),('e2','s','j2','Two','Episode',3600000,'season')"#,
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES
                    ('summer','s','u','e1','DirectPlay',3600,'2026-07-14T19:30:00Z','2026-07-14T20:30:00Z'),
                    ('after-midnight','s','u','e2','DirectPlay',3600,'2026-07-14T22:30:00Z','2026-07-14T23:30:00Z'),
                    ('winter','s','u','e1','DirectPlay',3600,'2026-01-10T20:15:00Z','2026-01-10T21:15:00Z'),
                    ('new-year','s','u','e1','DirectPlay',3600,'2025-12-31T23:30:00Z','2026-01-01T00:30:00Z')"#,
            ])
            .await;

        for (query, expected) in [
            ("dateFrom=2026-07-14&dateTo=2026-07-14", vec!["summer"]),
            (
                "dateFrom=2026-07-15&dateTo=2026-07-15",
                vec!["after-midnight"],
            ),
            ("hour=21", vec!["summer", "winter"]),
            ("hour=0", vec!["after-midnight", "new-year"]),
            ("hour=22", vec![]),
        ] {
            let uri = format!("/api/history?days=all&{query}");
            let (status, body) = client.get(&admin(), &uri).await;
            assert_eq!(status, StatusCode::OK, "{query} {body}");
            assert_eq!(pluck(&body["items"], "id"), expected, "{query}");
        }

        // The chart of the months shows whole years, whatever the selected period.
        let (_, dashboard) = client.get(&admin(), "/api/dashboard?timeRange=7d").await;
        assert_eq!(
            dashboard["monthlyWatchData"],
            json!([{"month": "2026_0", "hours": 2.0}, {"month": "2026_6", "hours": 2.0}])
        );

        // Two episodes of one season on the same day are two plays, as in the total.
        let (_, dashboard) = client
            .get(
                &admin(),
                "/api/dashboard?timeRange=custom&from=2026-07-01&to=2026-07-31",
            )
            .await;
        let plays = |field: &str| -> i64 {
            let days = dashboard["trendData"].as_array().unwrap();
            days.iter().filter_map(|day| day[field].as_i64()).sum()
        };
        assert_eq!(plays("totalViews"), 2);
        assert_eq!(plays("seriesPlays"), 2);
    }
}

#[tokio::test]
async fn health_counts_a_backup_made_by_hand() {
    let test = "health_counts_a_backup_made_by_hand";
    let directory = empty_directory("health-manual-backup");
    if !with_environment(test, &[("BACKUP_DIR", directory.to_str().unwrap())]) {
        return;
    }
    let directory = std::path::PathBuf::from(std::env::var("BACKUP_DIR").unwrap());
    let client = Client::sqlite().await;
    let last = async |client: &Client| {
        let (_, health) = client.get(&admin(), "/api/admin/health").await;
        health["status"]["backup"]["lastSuccessAt"].clone()
    };
    assert_eq!(last(&client).await, Value::Null);
    std::fs::write(
        directory.join("JellyTrack-manual-2026-06-01_00-00-00.zip"),
        "x",
    )
    .unwrap();
    assert!(last(&client).await.is_string());
}
