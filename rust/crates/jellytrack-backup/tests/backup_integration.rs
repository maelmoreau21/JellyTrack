//! Integration tests for `jellytrack-backup` mirroring Go's `internal/backup/*_test.go`.

use std::collections::BTreeMap;
use std::io::{Cursor, Read as _, Write as _};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use jellytrack_backup::{
    BackupError, BackupKey, BackupKeyRing, DEFAULT_MAX_BACKUP_IMPORT_BYTES, ENCRYPTED_MAGIC_V2,
    MAX_RETAINED_BACKUPS, RestoreMode, create_encrypted_backup_with_key, create_zip_backup,
    create_zip_backup_with_limit, export_global_settings, list_auto_backups,
    resolve_auto_backup_file, restore_backup_buffer, restore_backup_buffer_with_keys,
    trigger_auto_backup_with_key,
};
use jellytrack_db::TestDatabase;
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn build_zip(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for &(name, data) in entries {
            writer.start_file(name, opts)?;
            writer.write_all(data)?;
        }
        writer.finish()?;
    }
    Ok(cursor.into_inner())
}

#[tokio::test]
async fn backup_export_and_restore_roundtrip() {
    let test_db = TestDatabase::sqlite_temp().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    sqlx::query(r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('srv1','js1','Backup Server','http://localhost')"#)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u1','srv1','ju1','Mael')"#)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type") VALUES ('m1','srv1','jm1','Movie A','Movie')"#)
        .execute(pool)
        .await
        .unwrap();

    let zip_bytes = create_zip_backup(&test_db).await.unwrap();
    assert_ne!(zip_bytes.len(), 0);

    sqlx::query(r#"DELETE FROM "Media""#)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(r#"DELETE FROM "User""#)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(r#"DELETE FROM "Server""#)
        .execute(pool)
        .await
        .unwrap();

    let mode = restore_backup_buffer(&test_db, &zip_bytes, 10 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(mode, RestoreMode::Zip);
    assert_eq!(mode.as_str(), "zip");

    let servers: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server""#)
        .fetch_one(pool)
        .await
        .unwrap();
    let users: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "User""#)
        .fetch_one(pool)
        .await
        .unwrap();
    let media: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Media""#)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!((servers, users, media), (1, 1, 1));

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn legacy_v2_zip_restoration_populates_all_tables() {
    let test_db = TestDatabase::sqlite_temp().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    let db_json = br#"{
        "servers": [
            {"id": "srv-1", "jellyfinServerId": "jf-srv-1", "name": "Mon Serveur Jellyfin", "url": "http://192.168.1.50:8096", "isActive": true}
        ],
        "users": [
            {"id": "usr-1", "serverId": "srv-1", "jellyfinUserId": "jf-u-1", "username": "Mael", "isActive": true, "lastActive": "2026-10-07T20:00:00.000Z"}
        ],
        "media": [
            {"id": "med-1", "serverId": "srv-1", "jellyfinMediaId": "jf-m-1", "title": "Inception", "type": "Movie", "libraryName": "Films", "durationMs": 8880000, "genres": ["Action", "Sci-Fi"]}
        ],
        "playbackHistory": [
            {"id": "pb-1", "serverId": "srv-1", "userId": "usr-1", "mediaId": "med-1", "playMethod": "DirectPlay", "durationWatched": 5400, "startedAt": "2026-10-07T21:00:00.000Z", "clientName": "Jellyfin Web", "deviceName": "Chrome"}
        ],
        "dailyStats": [
            {"id": "ds-1", "date": "2026-10-07", "userId": "usr-1", "totalPlays": 1, "totalDuration": 5400, "directPlays": 1}
        ],
        "adminAuditLogs": [
            {"id": "log-1", "action": "LOGIN", "actorUsername": "admin", "details": {"ip": "127.0.0.1"}}
        ]
    }"#;

    let settings_json = br#"{
        "version": "2.0",
        "settings": {
            "excludedLibraries": ["Musique"],
            "discordWebhookUrl": "https://discord.com/webhook/test",
            "defaultLocale": "fr"
        }
    }"#;

    let archive =
        build_zip(&[("database.json", db_json), ("settings.json", settings_json)]).unwrap();
    let mode = restore_backup_buffer(&test_db, &archive, 10 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(mode, RestoreMode::Zip);

    let server_name: String =
        sqlx::query_scalar(r#"SELECT "name" FROM "Server" WHERE "id"='srv-1'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    let user_name: String =
        sqlx::query_scalar(r#"SELECT "username" FROM "User" WHERE "id"='usr-1'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    let media_title: String =
        sqlx::query_scalar(r#"SELECT "title" FROM "Media" WHERE "id"='med-1'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    let (client_name, watch_dur): (String, i64) = sqlx::query_as(
        r#"SELECT "clientName","durationWatched" FROM "PlaybackHistory" WHERE "id"='pb-1'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let excluded_libs: String = sqlx::query_scalar(
        r#"SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap();

    assert_eq!(server_name, "Mon Serveur Jellyfin");
    assert_eq!(user_name, "Mael");
    assert_eq!(media_title, "Inception");
    assert_eq!(client_name, "Jellyfin Web");
    assert_eq!(watch_dur, 5400);
    assert_eq!(excluded_libs, r#"["Musique"]"#);

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn zip_slip_and_zip_bomb_are_rejected() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();

    let evil_zip = build_zip(&[("../../evil.json", b"{}")]).unwrap();
    let err = restore_backup_buffer(&test_db, &evil_zip, 10 * 1024 * 1024)
        .await
        .unwrap_err();
    assert!(matches!(err, BackupError::PathTraversal(_)));

    let big_payload = format!(
        r#"{{"settings":{{"defaultLocale":"{}"}}}}"#,
        "a".repeat(2048)
    );
    let bomb_zip = build_zip(&[("settings.json", big_payload.as_bytes())]).unwrap();
    let err = restore_backup_buffer(&test_db, &bomb_zip, 512)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        BackupError::UncompressedTooLarge | BackupError::PayloadTooLarge
    ));

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn standard_backup_redacts_secrets_and_encrypted_backup_restores_all_fields() {
    let source = TestDatabase::sqlite_temp().await.unwrap();
    let src_pool = source.as_sqlite().unwrap();

    for stmt in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','j','Server','http://server','private-server-key')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')"#,
        r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES('u','person','2025-01-01')"#,
        r#"INSERT INTO "GlobalSettings"("id","pluginApiKey","discordWebhookUrl","ssoSettings") VALUES('global','private-plugin-key','private-webhook','{"clientSecret":"private-oidc-key"}')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","genres","size","isAvailable") VALUES('m','s','jm','Film','Movie','["Drama"]',9007199254740993,0)"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") VALUES('p','s','u','m','DirectPlay',3600)"#,
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('t','s','p','progress',0)"#,
    ] {
        sqlx::query(stmt).execute(src_pool).await.unwrap();
    }

    // Standard ZIP backup must redact all secrets and never emit fake database.sql.
    let standard = create_zip_backup(&source).await.unwrap();
    let mut archive = ZipArchive::new(Cursor::new(&standard)).unwrap();
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).unwrap();
        assert_ne!(entry.name(), "database.sql");
        let mut content = Vec::new();
        entry.read_to_end(&mut content).unwrap();
        assert!(
            !content.windows(8).any(|w| w == b"private-"),
            "plaintext export leaked secret in {}",
            entry.name()
        );
    }

    // Encrypted v2 backup keeps credentials and full 64-bit integer precision.
    let key_b64 = BASE64_STANDARD.encode([42u8; 32]);
    let key = BackupKey::parse(&key_b64).unwrap();
    let ring = BackupKeyRing::from_keys(Some(key.clone()), Vec::new());

    let encrypted = create_encrypted_backup_with_key(&source, &key)
        .await
        .unwrap();
    assert!(encrypted.starts_with(ENCRYPTED_MAGIC_V2));
    assert!(!encrypted.windows(8).any(|w| w == b"private-"));

    let target = TestDatabase::sqlite_temp().await.unwrap();
    let tgt_pool = target.as_sqlite().unwrap();

    let mode = restore_backup_buffer_with_keys(
        &target,
        &encrypted,
        DEFAULT_MAX_BACKUP_IMPORT_BYTES,
        Some(&ring),
    )
    .await
    .unwrap();
    assert_eq!(mode, RestoreMode::Zip);

    let api_key: String =
        sqlx::query_scalar(r#"SELECT "jellyfinApiKey" FROM "Server" WHERE "id"='s'"#)
            .fetch_one(tgt_pool)
            .await
            .unwrap();
    let plugin_key: String =
        sqlx::query_scalar(r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#)
            .fetch_one(tgt_pool)
            .await
            .unwrap();
    let person_id: String = sqlx::query_scalar(r#"SELECT "personId" FROM "PersonAccount""#)
        .fetch_one(tgt_pool)
        .await
        .unwrap();
    let (size, available): (i64, i64) =
        sqlx::query_as(r#"SELECT "size","isAvailable" FROM "Media" WHERE "id"='m'"#)
            .fetch_one(tgt_pool)
            .await
            .unwrap();
    let telemetry: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "TelemetryEvent" WHERE "playbackId"='p'"#)
            .fetch_one(tgt_pool)
            .await
            .unwrap();

    assert_eq!(api_key, "private-server-key");
    assert_eq!(plugin_key, "private-plugin-key");
    assert_eq!(person_id, "person");
    assert_eq!(size, 9_007_199_254_740_993);
    assert_eq!(available, 0);
    assert_eq!(telemetry, 1);

    // Tampered ciphertext must be rejected without modifying the target DB.
    let mut tampered = encrypted;
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    let err = restore_backup_buffer_with_keys(
        &target,
        &tampered,
        DEFAULT_MAX_BACKUP_IMPORT_BYTES,
        Some(&ring),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, BackupError::AuthenticationFailed));

    let server_count: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server""#)
        .fetch_one(tgt_pool)
        .await
        .unwrap();
    assert_eq!(server_count, 1);

    source.close().await.unwrap();
    target.close().await.unwrap();
}

#[tokio::test]
async fn restore_rejects_invalid_legacy_backups_without_data_loss() {
    let test_db = TestDatabase::sqlite_temp().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    sqlx::query(r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('keep','keep','Keep','http://fixture')"#)
        .execute(pool)
        .await
        .unwrap();

    let invalid_payloads = [
        "{}",
        "null",
        r#"{"unrelated":true}"#,
        r#"{"servers":null}"#,
        r#"{"servers":[{}]}"#,
        r#"{"servers":[],"users":["invalid"]}"#,
        r#"{"servers":[],"media":{}}"#,
        r#"{"settings":{"defaultLocale":"en"},"users":[]}"#,
        r#"{"servers":[],"telemetryEvents":[{"id":"e","serverId":"missing","playbackId":"missing"}]}"#,
        r#"{"servers":[],"dailyStats":[{"id":"duplicate","date":"2026-10-14"},{"id":"duplicate","date":"2026-10-14"}]}"#,
        r#"{"servers":[],"adminAuditLogs":[{"id":"duplicate","action":"TEST"},{"id":"duplicate","action":"TEST"}]}"#,
    ];

    for payload in invalid_payloads {
        let res = restore_backup_buffer(
            &test_db,
            payload.as_bytes(),
            DEFAULT_MAX_BACKUP_IMPORT_BYTES,
        )
        .await;
        assert!(res.is_err(), "invalid backup accepted: {payload}");

        let name: String = sqlx::query_scalar(r#"SELECT "name" FROM "Server" WHERE "id"='keep'"#)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(name, "Keep", "original DB changed on payload {payload}");
    }

    // Settings-only JSON import succeeds without deleting Server data.
    let mode = restore_backup_buffer(
        &test_db,
        br#"{"settings":{"defaultLocale":"en"}}"#,
        DEFAULT_MAX_BACKUP_IMPORT_BYTES,
    )
    .await
    .unwrap();
    assert_eq!(mode, RestoreMode::Json);

    let count: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server" WHERE "id"='keep'"#)
        .fetch_one(pool)
        .await
        .unwrap();
    let locale: String =
        sqlx::query_scalar(r#"SELECT "defaultLocale" FROM "GlobalSettings" WHERE "id"='global'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(locale, "en");

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn settings_backup_preserves_sections_and_omitted_secrets() {
    let source = TestDatabase::sqlite_temp().await.unwrap();
    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","discordAlertsEnabled","discordWebhookUrl","ssoSettings","pluginApiKey","pluginPreviousApiKey","resolutionThresholds","pluginTelemetrySettings","wrappedVisible")
           VALUES('global',1,'https://discord.com/api/webhooks/1/test-secret','{"clientSecret":"test-sso-secret","clientId":"test-client"}','test-plugin-secret','test-previous-secret','{"completionRules":{"default":{"completedThreshold":75}},"schedulerIntervals":{"backupEveryHours":48}}','{"precisionProfile":"balanced"}',0)"#,
    )
    .execute(source.as_sqlite().unwrap())
    .await
    .unwrap();

    let exported = export_global_settings(&source).await.unwrap();
    assert_eq!(exported["pluginApiKey"], "test-plugin-secret");
    assert_eq!(exported["ssoSettings"]["clientSecret"], "test-sso-secret");
    assert_eq!(exported["wrappedVisible"], false);
    assert!(!exported["pluginTelemetrySettings"].is_null());

    // Restore settings-only into a fresh DB.
    let target = TestDatabase::sqlite_temp().await.unwrap();
    let settings_payload = serde_json::json!({ "settings": exported }).to_string();
    restore_backup_buffer(
        &target,
        settings_payload.as_bytes(),
        DEFAULT_MAX_BACKUP_IMPORT_BYTES,
    )
    .await
    .unwrap();

    let restored = export_global_settings(&target).await.unwrap();
    for key in [
        "discordWebhookUrl",
        "discordAlertsEnabled",
        "ssoSettings",
        "pluginApiKey",
        "pluginPreviousApiKey",
        "resolutionThresholds",
        "pluginTelemetrySettings",
        "wrappedVisible",
    ] {
        assert_eq!(exported[key], restored[key], "field {key} changed");
    }

    // Legacy partial settings update must NOT erase omitted secrets.
    restore_backup_buffer(
        &target,
        br#"{"settings":{"defaultLocale":"fr"}}"#,
        DEFAULT_MAX_BACKUP_IMPORT_BYTES,
    )
    .await
    .unwrap();

    let after = export_global_settings(&target).await.unwrap();
    assert_eq!(after["defaultLocale"], "fr");
    assert_eq!(after["pluginApiKey"], "test-plugin-secret");
    assert_eq!(after["ssoSettings"]["clientSecret"], "test-sso-secret");

    source.close().await.unwrap();
    target.close().await.unwrap();
}

#[tokio::test]
async fn auto_backup_manager_and_separate_rotation_match_go() {
    let backup_dir = TempDir::new().unwrap();
    let test_db = TestDatabase::sqlite_temp().await.unwrap();

    // Seed MAX_RETAINED_BACKUPS + 2 older backups of each kind.
    for idx in 1..=(MAX_RETAINED_BACKUPS + 2) {
        for kind in ["auto", "manuelle"] {
            let name = format!("JellyTrack-{kind}-2026-01-{idx:02}_03-30-00.zip");
            let path = backup_dir.path().join(&name);
            std::fs::write(&path, b"x").unwrap();
        }
    }

    // Trigger an auto backup (unencrypted -> .zip).
    let file_name = trigger_auto_backup_with_key(&test_db, backup_dir.path(), "auto", None)
        .await
        .unwrap();
    assert!(file_name.starts_with("JellyTrack-auto-"));
    assert!(
        std::path::Path::new(&file_name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    );

    let resolved = resolve_auto_backup_file(backup_dir.path(), &file_name).unwrap();
    assert!(resolved.exists());
    assert!(resolve_auto_backup_file(backup_dir.path(), "../evil.zip").is_err());

    let items = list_auto_backups(backup_dir.path()).unwrap();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in &items {
        *counts.entry(item.kind.clone()).or_insert(0) += 1;
    }
    assert_eq!(counts.get("auto").copied(), Some(MAX_RETAINED_BACKUPS));
    assert_eq!(counts.get("manual").copied(), Some(MAX_RETAINED_BACKUPS));

    // Trigger an encrypted manual backup (-> .jtb).
    let key = BackupKey::from_bytes([9u8; 32]);
    let manual_name =
        trigger_auto_backup_with_key(&test_db, backup_dir.path(), "manual", Some(&key))
            .await
            .unwrap();
    assert!(manual_name.starts_with("JellyTrack-manuelle-"));
    assert!(
        std::path::Path::new(&manual_name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jtb"))
    );

    // No temporary files should remain.
    for entry in std::fs::read_dir(backup_dir.path()).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".jellytrack-backup-"),
            "temporary file left behind: {name}"
        );
    }

    // SystemHealthState backup field must have been recorded.
    let backup_state: String =
        sqlx::query_scalar(r#"SELECT "backup" FROM "SystemHealthState" WHERE "id"='global'"#)
            .fetch_one(test_db.as_sqlite().unwrap())
            .await
            .unwrap();
    assert!(backup_state.contains(&manual_name));

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn backup_refuses_archive_exceeding_restorable_limit() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let err = create_zip_backup_with_limit(&test_db, 200)
        .await
        .unwrap_err();
    assert!(matches!(err, BackupError::TooLarge));
    test_db.close().await.unwrap();
}

#[tokio::test]
async fn wrapped_json_data_envelope_and_snapshot_validation_work() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    // Wrapped {"data": ...} legacy JSON envelope is supported.
    let wrapped = br#"{
        "data": {
            "servers": [{"id": "s-wrap", "jellyfinServerId": "jf-wrap", "name": "Wrapped", "url": "http://localhost:8096"}],
            "settings": {"defaultLocale": "de"}
        }
    }"#;
    let mode = restore_backup_buffer(&test_db, wrapped, DEFAULT_MAX_BACKUP_IMPORT_BYTES)
        .await
        .unwrap();
    assert_eq!(mode, RestoreMode::Json);

    let name: String = sqlx::query_scalar(r#"SELECT "name" FROM "Server" WHERE "id"='s-wrap'"#)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(name, "Wrapped");

    // Unsupported snapshotFormat must fail without altering DB.
    let bad_version = br#"{"snapshotFormat": 99, "servers": []}"#;
    let err = restore_backup_buffer(&test_db, bad_version, DEFAULT_MAX_BACKUP_IMPORT_BYTES)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unsupported snapshot format"));

    // Unknown column in snapshotFormat=1 must fail atomically without data loss.
    let bad_col = br#"{
        "snapshotFormat": 1,
        "servers": [{"id": "s2", "nonExistentCol": 123}],
        "users": [], "media": [], "playbackHistory": [],
        "telemetryEvents": [], "dailyStats": [], "adminAuditLogs": [], "personAccounts": [],
        "settings": {}
    }"#;
    let err = restore_backup_buffer(&test_db, bad_col, DEFAULT_MAX_BACKUP_IMPORT_BYTES)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unknown Server column"));

    let still_present: String =
        sqlx::query_scalar(r#"SELECT "name" FROM "Server" WHERE "id"='s-wrap'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(still_present, "Wrapped");

    test_db.close().await.unwrap();
}
