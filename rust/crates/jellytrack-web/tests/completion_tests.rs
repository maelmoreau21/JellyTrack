//! When a title counts as finished, on both databases.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use jellytrack_db::format_utc;
use serde_json::json;

use client::{Client, admin, pluck};

#[tokio::test]
async fn a_title_is_finished_when_its_end_was_reached() {
    for client in Client::each_database().await {
        let at = |hours: i64| format_utc(Utc::now() - Duration::hours(hours));
        let play = |id: &str, media: &str, seconds: i64, reached: &str, hours: i64| {
            format!(
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","maxPositionMs","startedAt","endedAt") VALUES('{id}','s','u','{media}','DirectPlay',{seconds},{reached},'{0}','{0}')"#,
                at(hours)
            )
        };
        let mut statements = vec![
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#.to_owned(),
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')"#.to_owned(),
        ];
        for media in ["replayed", "resumed", "skipped", "old"] {
            statements.push(format!(
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","collectionType","durationMs") VALUES('{media}','s','j{media}','{media}','Movie','movies',6000000)"#
            ));
        }
        statements.extend([
            // The first half twice, then both halves, then the end after a jump.
            play("1", "replayed", 3000, "3000000", 9),
            play("2", "replayed", 3000, "3000000", 5),
            play("3", "resumed", 3000, "3000000", 9),
            play("4", "resumed", 3000, "6000000", 5),
            play("5", "skipped", 1500, "6000000", 5),
            // Recorded before the furthest point was.
            play("6", "old", 3000, "NULL", 9),
            play("7", "old", 3000, "6000000", 5),
        ]);
        let statements: Vec<&str> = statements.iter().map(String::as_str).collect();
        client.run(&statements).await;

        let titles = async |bucket: &str| {
            let uri = format!("/api/history?days=all&completion={bucket}");
            let (status, history) = client.get(&admin(), &uri).await;
            assert_eq!(status, StatusCode::OK, "{history}");
            let mut titles = pluck(&history["items"], "mediaId");
            titles.dedup();
            titles
        };
        let chart = async || {
            let (_, dashboard) = client.get(&admin(), "/api/dashboard?timeRange=7d").await;
            dashboard["completionData"].clone()
        };
        assert_eq!(titles("completed").await, ["old", "resumed"]);
        assert_eq!(titles("partial").await, ["replayed", "skipped"]);
        assert_eq!(
            chart().await,
            json!([{ "name": "completed", "value": 2.0 }, { "name": "partial", "value": 2.0 }])
        );

        // The thresholds of the settings decide for the charts as for the history.
        let rules = json!({ "libraries": { "movies": { "completedThreshold": 50 } } });
        let settings = json!({ "resolutionThresholds": { "completionRules": rules } });
        let (status, answer) = client.post(&admin(), "/api/settings", settings).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(titles("completed").await, ["old", "replayed", "resumed"]);
        assert_eq!(chart().await[0]["value"], 3.0);
    }
}
