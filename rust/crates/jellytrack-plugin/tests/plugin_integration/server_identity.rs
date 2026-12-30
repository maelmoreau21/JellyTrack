//! Which stored server an event may reach, and what it may change there.

use super::*;

const COMPACT: &str = "00112233445566778899aabbccddeeff";
const DASHED: &str = "00112233-4455-6677-8899-aabbccddeeff";

async fn insert_server(db: &TestDatabase, remote_id: &str, url: &str, api_key: &str, active: bool) {
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('existing',?,'Existing',?,?,?)"#,
    )
    .bind(remote_id)
    .bind(url)
    .bind(api_key)
    .bind(active)
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();
}

async fn stored_server(db: &TestDatabase) -> (String, String, String) {
    sqlx::query_as(r#"SELECT "jellyfinServerId","name","url" FROM "Server" WHERE "id"='existing'"#)
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_reported_url_only_fills_a_missing_configuration() {
    for (stored, api_key, reported, want) in [
        ("", "", "http://jellyfin:8096/", "http://jellyfin:8096"),
        (
            "http://localhost",
            "",
            "http://jellyfin:8096",
            "http://jellyfin:8096",
        ),
        (
            "http://localhost",
            "secret",
            "http://attacker.example",
            "http://localhost",
        ),
        ("", "", "http://169.254.169.254/latest", ""),
        ("", "", "javascript:alert(1)", ""),
    ] {
        let (db, handler, _, _) = test_env().await;
        insert_server(&db, "jf-test", stored, api_key, true).await;
        let mut payload = base_event("Heartbeat");
        payload["serverUrl"] = json!(reported);
        assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);
        assert_eq!(stored_server(&db).await.2, want, "{stored} <- {reported}");
    }
}

#[tokio::test]
async fn a_scoped_key_accepts_every_spelling_of_its_server_only() {
    for stored in [DASHED, COMPACT, &COMPACT.to_uppercase()] {
        for scope in [DASHED, COMPACT, &DASHED.to_uppercase()] {
            let (db, handler, _, hash) = test_env().await;
            insert_server(&db, stored, "http://configured:8096", "", true).await;
            let key = scoped_key(&hash, scope).unwrap();
            let mut payload = base_event("Heartbeat");
            payload["serverId"] = json!(COMPACT.to_uppercase());
            payload.as_object_mut().unwrap().remove("serverUrl");
            assert_eq!(send(&handler, &key, &payload).await.status, 200);
            assert_eq!(query_i64(&db, r#"SELECT COUNT(*) FROM "Server""#).await, 1);
            let (id, _, url) = stored_server(&db).await;
            assert_eq!(
                (id.as_str(), url.as_str()),
                (stored, "http://configured:8096")
            );

            payload["serverId"] = json!("11112233445566778899aabbccddeeff");
            assert_eq!(send(&handler, &key, &payload).await.status, 403);
        }
    }
}

#[tokio::test]
async fn an_alias_is_trusted_only_when_its_server_confirms_the_identity() {
    let confirmed = format!(r#"{{"Id":"{COMPACT}"}}"#);
    let respelled = format!(r#"{{"Id":"{}"}}"#, DASHED.to_uppercase());
    let oversized = " ".repeat(65_537);
    let other_uuid = "f".repeat(32);
    for (scope, status, body, expected) in [
        ("srv:jellyfin_8096", StatusCode::OK, confirmed.as_str(), 200),
        ("master", StatusCode::OK, &respelled, 200),
        (
            "master",
            StatusCode::OK,
            r#"{"Id":"different-server"}"#,
            403,
        ),
        ("master", StatusCode::OK, r#"{"Id":""}"#, 403),
        ("master", StatusCode::OK, "{", 403),
        ("master", StatusCode::OK, &oversized, 403),
        ("master", StatusCode::SERVICE_UNAVAILABLE, &confirmed, 403),
        // A key issued for an established identity is never remapped.
        (&other_uuid, StatusCode::OK, &confirmed, 403),
    ] {
        let (db, handler, _, hash) = test_env().await;
        let answer = body.to_owned();
        let url = spawn(Router::new().route(
            "/jellyfin/System/Info/Public",
            get(move |headers: HeaderMap| async move {
                assert!(headers.get("authorization").is_none());
                assert!(headers.get("x-mediabrowser-token").is_none());
                (status, answer)
            }),
        ))
        .await
            + "/jellyfin";
        insert_server(&db, scope, &url, "", true).await;

        let mut payload = base_event("Heartbeat");
        payload["serverId"] = json!(COMPACT);
        payload["serverUrl"] = json!("http://untrusted-plugin-url:8096");
        payload["serverName"] = json!("Untrusted name");
        let response = send(&handler, &scoped_key(&hash, scope).unwrap(), &payload).await;
        assert_eq!(response.status, expected, "{scope} {status} {body:.40}");
        assert_eq!(query_i64(&db, r#"SELECT COUNT(*) FROM "Server""#).await, 1);
        assert_eq!(
            stored_server(&db).await,
            (scope.to_owned(), "Existing".to_owned(), url)
        );
    }
}

#[tokio::test]
async fn unknown_inactive_and_conflicting_aliases_are_not_even_probed() {
    for mode in ["unknown", "inactive", "conflicting"] {
        let (db, handler, _, _) = test_env().await;
        let probed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&probed);
        let url = spawn(Router::new().fallback(move || async move {
            flag.store(true, Ordering::SeqCst);
            r#"{"Id":"actual"}"#
        }))
        .await;
        if mode != "unknown" {
            insert_server(&db, "master", &url, "", mode != "inactive").await;
        }
        if mode == "conflicting" {
            sqlx::query(r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('other','actual','Other','http://other')"#)
                .execute(db.as_sqlite().unwrap())
                .await
                .unwrap();
        }
        let resolved =
            verify_legacy_server(db.db(), handler.identity_cache(), "master", "actual").await;
        assert!(resolved.is_none(), "{mode}");
        assert!(!probed.load(Ordering::SeqCst), "{mode}");
    }
}
