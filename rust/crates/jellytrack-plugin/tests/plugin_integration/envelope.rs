//! Refusals decided before an event is read.

use super::*;

#[tokio::test]
async fn an_oversized_body_gets_the_audited_json_answer() {
    let (db, handler, _, _) = test_env().await;
    let response = handler
        .axum_router()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/plugin/events")
                .header("content-type", "application/json")
                .header("x-api-key", TEST_KEY)
                .body(Body::from(vec![b' '; 3 << 20]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        response.headers()["content-type"],
        "application/json; charset=utf-8"
    );
    assert_eq!(
        query_i64(
            &db,
            r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action"='plugin.events.payload_too_large'"#
        )
        .await,
        1
    );
}

#[tokio::test]
async fn excluding_a_library_by_name_keeps_the_others_of_its_kind() {
    let (db, handler, _, _) = test_env().await;
    for (excluded, stored) in [(r#"["Films"]"#, 1), (r#"["movies"]"#, 0)] {
        sqlx::query(r#"UPDATE "GlobalSettings" SET "excludedLibraries"=?"#)
            .bind(excluded)
            .execute(db.as_sqlite().unwrap())
            .await
            .unwrap();
        sqlx::query(r#"DELETE FROM "PlaybackHistory""#)
            .execute(db.as_sqlite().unwrap())
            .await
            .unwrap();
        let mut payload = base_event("MediaDownloaded");
        payload["media"]["libraryName"] = json!("Films 4K");
        payload["media"]["collectionType"] = json!("movies");
        assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);
        assert_eq!(
            query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
            stored,
            "{excluded}"
        );
    }
}
