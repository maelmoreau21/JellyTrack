//! When playbacks are merged or kept apart, and which starts are announced.

use super::*;

const POSITION: i64 = 60 * 10_000_000;

async fn execute(db: &TestDatabase, sql: &'static str) {
    sqlx::query(sql)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();
}

fn in_session(mut payload: Value, session: &str) -> Value {
    payload["sessionId"] = json!(session);
    payload["session"]["sessionId"] = json!(session);
    payload
}

#[tokio::test]
async fn distinct_playbacks_are_never_merged() {
    for scenario in ["parallel", "different device", "disabled", "expired"] {
        let (db, handler, _, _) = test_env().await;
        let mut start = base_event("PlaybackStart");
        start["positionTicks"] = json!(POSITION);
        assert_eq!(send(&handler, TEST_KEY, &start).await.status, 200);
        if scenario != "parallel" {
            let stop = base_event("PlaybackStop");
            assert_eq!(send(&handler, TEST_KEY, &stop).await.status, 200);
        }
        let mut next = start.clone();
        match scenario {
            "disabled" => {
                execute(
                    &db,
                    r#"UPDATE "GlobalSettings" SET "pluginTelemetrySettings"='{"mergeWindowSeconds":0}'"#,
                )
                .await;
            }
            "expired" => {
                execute(
                    &db,
                    r#"UPDATE "PlaybackHistory" SET "endedAt"='2000-01-01T00:00:00Z'"#,
                )
                .await;
            }
            _ => {
                next = in_session(next, "second-session");
                next["session"]["deviceName"] = json!("Second Browser");
            }
        }
        assert_eq!(send(&handler, TEST_KEY, &next).await.status, 200);
        assert_eq!(
            query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
            2,
            "{scenario}"
        );
    }
}

#[tokio::test]
async fn starting_another_media_closes_the_previous_playback() {
    let (db, handler, _, _) = test_env().await;
    let first = base_event("PlaybackStart");
    let mut second = base_event("PlaybackStart");
    second["media"]["jellyfinMediaId"] = json!("second-media");
    for payload in [first, second] {
        assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);
    }
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
        2
    );
    let linked = query_i64(
        &db,
        r#"SELECT COUNT(*) FROM "PlaybackHistory" p LEFT JOIN "ActiveStream" a ON a."playbackId"=p."id" AND a."mediaId"=p."mediaId" WHERE (p."endedAt" IS NULL)=(a."id" IS NOT NULL)"#,
    )
    .await;
    assert_eq!(linked, 2, "only the new playback may stay open");
}

async fn alert_on(db: &TestDatabase, enabled: bool, condition: &str, webhook: &str) {
    sqlx::query(
        r#"UPDATE "GlobalSettings" SET "discordAlertsEnabled"=?,"discordAlertCondition"=?,"discordWebhookUrl"=?,"maxConcurrentTranscodes"=0"#,
    )
    .bind(enabled)
    .bind(condition)
    .bind(webhook)
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();
}

const WEBHOOK: &str = "https://discord.com/api/webhooks/1/test";

#[tokio::test]
async fn alerts_need_an_enabled_discord_webhook() {
    for (enabled, webhook, sent) in [
        (true, WEBHOOK, 1),
        (false, WEBHOOK, 0),
        (true, "http://localhost/api/webhooks/1/test", 0),
    ] {
        let (db, handler, transport, _) = test_env().await;
        alert_on(&db, enabled, "ALL", webhook).await;
        let start = base_event("PlaybackStart");
        assert_eq!(send(&handler, TEST_KEY, &start).await.status, 200);
        handler.wait_for_notifications().await;
        let embeds = transport.embeds().await;
        assert_eq!(embeds.len(), sent, "{enabled} {webhook}");
        for embed in embeds {
            assert_eq!(embed["title"], json!("🎬 Now Playing: Film test"));
        }
    }
}

#[tokio::test]
async fn new_address_alerts_are_scoped_to_the_user_and_the_server() {
    let (db, handler, transport, _) = test_env().await;
    alert_on(&db, true, "NEW_IP_ONLY", WEBHOOK).await;
    let mut start = base_event("PlaybackStart");
    start["session"]["ipAddress"] = json!("203.0.113.10");
    let mut same_address = in_session(start.clone(), "second");
    // Dual-stack servers report IPv4 clients in this form.
    same_address["session"]["ipAddress"] = json!("::ffff:203.0.113.10");
    let mut other_server = in_session(start.clone(), "third");
    other_server["serverId"] = json!("jf-other");
    other_server["serverUrl"] = json!("http://jellyfin-other:8096");
    let mut other_user = in_session(start.clone(), "fourth");
    other_user["user"]["jellyfinUserId"] = json!("jf-other-user");

    for (payload, total) in [
        (start, 1),
        (same_address, 1),
        (other_server, 2),
        (other_user, 3),
    ] {
        assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);
        handler.wait_for_notifications().await;
        assert_eq!(transport.embeds().await.len(), total, "{payload}");
    }
}

#[tokio::test]
async fn time_spent_paused_is_not_watched() {
    // The clock only stands in for a client that gives no position and is not paused.
    for (position, paused, watched) in [(POSITION, true, 10), (0, true, 10), (0, false, 40)] {
        let (db, handler, _, _) = test_env().await;
        let start = base_event("PlaybackStart");
        let mut progress = base_event("PlaybackProgress");
        progress["positionTicks"] = json!(POSITION);
        progress["isPaused"] = json!(paused);
        for payload in [&start, &progress] {
            assert_eq!(send(&handler, TEST_KEY, payload).await.status, 200);
        }
        if paused {
            let mut pause = base_event("PlaybackStateChanged");
            pause["changeType"] = json!("pause");
            assert_eq!(send(&handler, TEST_KEY, &pause).await.status, 200);
        }
        execute(&db, r#"UPDATE "PlaybackHistory" SET "durationWatched"=10"#).await;
        let last = jellytrack_db::format_utc(chrono::Utc::now() - chrono::Duration::seconds(30));
        sqlx::query(r#"UPDATE "ActiveStream" SET "lastPingAt"=?"#)
            .bind(last)
            .execute(db.as_sqlite().unwrap())
            .await
            .unwrap();
        let mut stop = base_event("PlaybackStop");
        stop["positionTicks"] = json!(position);
        assert_eq!(send(&handler, TEST_KEY, &stop).await.status, 200);
        let stored = query_i64(&db, r#"SELECT "durationWatched" FROM "PlaybackHistory""#).await;
        assert!(
            (watched..=watched + 1).contains(&stored),
            "{position} {paused}: {stored}"
        );
        let reached = query_i64(&db, r#"SELECT "maxPositionMs" FROM "PlaybackHistory""#).await;
        assert_eq!(reached, 60_000);
    }
}
