//! Integration tests for the live dashboard stream (`GET /api/dashboard/live`).

mod support;

use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use axum::http::header::COOKIE;
use axum::http::{Request, StatusCode};
use serde_json::Value;
use tokio::time::timeout;
use tokio_stream::StreamExt as _;
use tower::ServiceExt as _;

use support::{TestApp, TestResult};

/// Returns the next dashboard snapshot, skipping retry hints and heartbeats.
async fn next_snapshot(events: &mut BodyDataStream) -> Result<Value, Box<dyn std::error::Error>> {
    while let Some(chunk) = events.next().await {
        let chunk = chunk?;
        for line in std::str::from_utf8(&chunk)?.lines() {
            if let Some(data) = line.strip_prefix("data: ") {
                return Ok(serde_json::from_str(data)?);
            }
        }
    }
    Err("stream ended".into())
}

#[tokio::test]
async fn live_snapshots_keep_the_server_filter_and_wait_between_ticks() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    for sql in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','ja','A','http://a'),('b','jb','B','http://b'),('c','jc','C','http://c')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('ua','a','ju','U'),('ub','b','ju','U'),('uc','c','ju','U')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('ma','a','jm','M','Movie'),('mb','b','jm','M','Movie'),('mc','c','jm','M','Movie')"#,
        r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod") VALUES('sa','a','sa','ua','ma','DirectPlay'),('sb','b','sb','ub','mb','DirectPlay'),('sc','c','sc','uc','mc','DirectPlay')"#,
    ] {
        sqlx::query(sql).execute(pool).await?;
    }
    let user = app.create_session_cookie("Alice", "user").await?;
    let (status, _) = app.get_json("/api/dashboard/live", Some(&user)).await?;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let admin = app.create_session_cookie("Admin", "admin").await?;

    for (uri, scope_cookie) in [
        ("/api/dashboard/live?servers=a,b", ""),
        ("/api/dashboard/live", "; jellytrack_server_scope=a%2Cb"),
    ] {
        let request = Request::builder()
            .uri(uri)
            .header(COOKIE, format!("{admin}{scope_cookie}"))
            .body(Body::empty())?;
        let response = app.router.clone().oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let mut events = response.into_body().into_data_stream();

        let first = next_snapshot(&mut events).await?;
        let mut servers: Vec<&str> = first["streams"]["streams"]
            .as_array()
            .ok_or("streams")?
            .iter()
            .filter_map(|stream| stream["serverId"].as_str())
            .collect();
        servers.sort_unstable();
        assert_eq!(servers, ["a", "b"], "uri={uri}");

        // The second snapshot differs (no hardware), so it would be sent at once.
        assert!(
            timeout(Duration::from_secs(1), next_snapshot(&mut events))
                .await
                .is_err(),
            "second snapshot sent without waiting"
        );
    }

    app.tdb.close().await?;
    Ok(())
}
