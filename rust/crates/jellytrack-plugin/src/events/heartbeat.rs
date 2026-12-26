//! `Heartbeat` ingestion and monitor health state polling.
//!
//! Batches `ServerConnectionState`, `GlobalSettings`, `SystemHealthState`, and
//! `SystemHealthEvent` writes into a single transaction to minimize SQLite WAL
//! write-lock round-trips on the high-frequency heartbeat path.

use std::time::{Duration, Instant};

use chrono::Utc;
use jellytrack_core::pqtls::Transport;
use jellytrack_db::{Database, format_utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::PluginHandler;
use crate::error::PluginResult;
use crate::payload::{
    array_value, first_str, json_text, non_negative_integer, nullable_string, object_ref,
};

const MONITOR_POLL_INTERVAL: Duration = Duration::from_secs(10);

impl PluginHandler {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn handle_heartbeat(
        &self,
        payload: &Map<String, Value>,
        server_id: &str,
        schema_ver: i32,
        transport: Option<Transport>,
    ) -> PluginResult<(u16, Value)> {
        let users = array_value(payload, &["users", "Users"]);
        let mut synced = 0usize;
        for raw in users {
            let Some(user) = raw.as_object() else {
                continue;
            };
            let id = first_str(user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
            let name = first_str(user, &["username", "Username", "name", "Name"]);
            if id.is_empty() || name.is_empty() {
                continue;
            }
            crate::catalogue::upsert_user(&self.db, server_id, id, name, false).await?;
            synced += 1;
        }

        let metrics = object_ref(payload, &["pluginMetrics", "PluginMetrics"]);
        let empty_metrics = Map::new();
        let metrics_ref = metrics.unwrap_or(&empty_metrics);

        self.mark_monitor_poll(users.len()).await?;

        let plugin_version_str = first_str(payload, &["pluginVersion", "PluginVersion"]);
        let jellyfin_version_str = first_str(payload, &["jellyfinVersion", "JellyfinVersion"]);

        let mut details = Map::new();
        details.insert("sessions".to_owned(), Value::from(users.len()));
        details.insert(
            "version".to_owned(),
            Value::String(plugin_version_str.to_owned()),
        );
        details.insert(
            "jellyfinVersion".to_owned(),
            Value::String(jellyfin_version_str.to_owned()),
        );
        details.insert("eventSchemaVersion".to_owned(), Value::from(schema_ver));
        details.insert(
            "heartbeatIntervalSeconds".to_owned(),
            non_negative_integer(
                payload,
                &["heartbeatIntervalSeconds", "HeartbeatIntervalSeconds"],
            )
            .map_or(Value::Null, Value::from),
        );
        details.insert(
            "queueDepth".to_owned(),
            non_negative_integer(metrics_ref, &["queueDepth", "QueueDepth"])
                .map_or(Value::Null, Value::from),
        );
        details.insert(
            "retries".to_owned(),
            non_negative_integer(
                metrics_ref,
                &["retries", "Retries", "retryCount", "RetryCount"],
            )
            .map_or(Value::Null, Value::from),
        );
        details.insert(
            "lastHttpCode".to_owned(),
            non_negative_integer(
                metrics_ref,
                &[
                    "lastHttpCode",
                    "LastHttpCode",
                    "lastHttpStatusCode",
                    "LastHttpStatusCode",
                ],
            )
            .map_or(Value::Null, Value::from),
        );
        details.insert(
            "coalescedProgressEvents".to_owned(),
            non_negative_integer(
                metrics_ref,
                &["coalescedProgressEvents", "CoalescedProgressEvents"],
            )
            .map_or(Value::Null, Value::from),
        );
        if let Some(t) = transport
            && let Ok(val) = serde_json::to_value(t)
        {
            details.insert("transport".to_owned(), val);
        }

        let now = Utc::now();
        let now_str = format_utc(now);
        let plugin_version = nullable_string(plugin_version_str);
        let server_name = first_str(payload, &["serverName", "ServerName"]);
        let health_event_id = Uuid::new_v4().to_string();
        let message = format!("Monitor heartbeat received ({} sessions)", users.len());
        let details_json = json_text(&details);

        match &self.db {
            Database::Sqlite(pool) => {
                let mut tx = pool.begin().await?;
                sqlx::query(
                    r#"INSERT INTO "ServerConnectionState"("serverId","status","lastAttemptAt","lastConnectedAt","latencyMs")
                       VALUES(?,'online',?,?,NULL)
                       ON CONFLICT("serverId") DO UPDATE SET
                         "status"=excluded."status",
                         "lastAttemptAt"=excluded."lastAttemptAt",
                         "lastConnectedAt"=COALESCE(excluded."lastConnectedAt","ServerConnectionState"."lastConnectedAt"),
                         "latencyMs"=COALESCE(excluded."latencyMs","ServerConnectionState"."latencyMs")"#,
                )
                .bind(server_id)
                .bind(&now_str)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id","pluginLastSeen","pluginVersion","pluginServerName")
                       VALUES ('global',?,?,?)
                       ON CONFLICT("id") DO UPDATE SET
                         "pluginLastSeen"=excluded."pluginLastSeen",
                         "pluginVersion"=excluded."pluginVersion",
                         "pluginServerName"=excluded."pluginServerName""#,
                )
                .bind(&now_str)
                .bind(plugin_version.as_deref())
                .bind(server_name)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthEvent" ("id","source","kind","message","details","createdAt")
                       VALUES (?,'monitor','monitor_ping',?,?,?)"#,
                )
                .bind(&health_event_id)
                .bind(&message)
                .bind(&details_json)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;

                tx.commit().await?;
            }
            Database::Postgres(pool) => {
                let mut tx = pool.begin().await?;
                sqlx::query(
                    r#"INSERT INTO "ServerConnectionState"("serverId","status","lastAttemptAt","lastConnectedAt","latencyMs")
                       VALUES($1,'online',$2,$3,NULL)
                       ON CONFLICT("serverId") DO UPDATE SET
                         "status"=excluded."status",
                         "lastAttemptAt"=excluded."lastAttemptAt",
                         "lastConnectedAt"=COALESCE(excluded."lastConnectedAt","ServerConnectionState"."lastConnectedAt"),
                         "latencyMs"=COALESCE(excluded."latencyMs","ServerConnectionState"."latencyMs")"#,
                )
                .bind(server_id)
                .bind(&now_str)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id","pluginLastSeen","pluginVersion","pluginServerName")
                       VALUES ('global',$1,$2,$3)
                       ON CONFLICT("id") DO UPDATE SET
                         "pluginLastSeen"=excluded."pluginLastSeen",
                         "pluginVersion"=excluded."pluginVersion",
                         "pluginServerName"=excluded."pluginServerName""#,
                )
                .bind(now)
                .bind(plugin_version.as_deref())
                .bind(server_name)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthEvent" ("id","source","kind","message","details","createdAt")
                       VALUES ($1,'monitor','monitor_ping',$2,CAST($3 AS JSONB),$4)"#,
                )
                .bind(&health_event_id)
                .bind(&message)
                .bind(&details_json)
                .bind(now)
                .execute(&mut *tx)
                .await?;

                tx.commit().await?;
            }
        }

        Ok((
            200,
            json!({
                "success": true,
                "message": format!("Heartbeat OK, {synced} users synced."),
            }),
        ))
    }

    pub(crate) async fn mark_monitor_poll(&self, session_count: usize) -> PluginResult<()> {
        let now_instant = Instant::now();
        {
            let guard = self
                .monitor_last_poll
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(last) = *guard
                && now_instant.saturating_duration_since(last) < MONITOR_POLL_INTERVAL
            {
                return Ok(());
            }
        }

        let _write_guard = self.monitor_write_mu.lock().await;
        let check_instant = Instant::now();
        {
            let guard = self
                .monitor_last_poll
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(last) = *guard
                && check_instant.saturating_duration_since(last) < MONITOR_POLL_INTERVAL
            {
                return Ok(());
            }
        }

        let now = Utc::now();
        let now_str = format_utc(now);

        match &self.db {
            Database::Sqlite(pool) => {
                let mut tx = pool.begin().await?;
                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(&mut *tx)
                .await?;

                let raw: String = sqlx::query_scalar(
                    r#"SELECT "monitor" FROM "SystemHealthState" WHERE "id"='global'"#,
                )
                .fetch_one(&mut *tx)
                .await?;
                let mut state: Map<String, Value> = serde_json::from_str(&raw).unwrap_or_default();
                populate_monitor_state(&mut state, session_count, &now_str);

                sqlx::query(
                    r#"UPDATE "SystemHealthState" SET "monitor"=?,"updatedAt"=? WHERE "id"='global'"#,
                )
                .bind(json_text(&state))
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "GlobalSettings"("id","pluginLastSeen") VALUES('global',?) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen""#,
                )
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;

                tx.commit().await?;
            }
            Database::Postgres(pool) => {
                let mut tx = pool.begin().await?;
                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(&mut *tx)
                .await?;

                let raw: String = sqlx::query_scalar(
                    r#"SELECT "monitor"::text FROM "SystemHealthState" WHERE "id"='global'"#,
                )
                .fetch_one(&mut *tx)
                .await?;
                let mut state: Map<String, Value> = serde_json::from_str(&raw).unwrap_or_default();
                populate_monitor_state(&mut state, session_count, &now_str);

                sqlx::query(
                    r#"UPDATE "SystemHealthState" SET "monitor"=CAST($1 AS JSONB),"updatedAt"=$2 WHERE "id"='global'"#,
                )
                .bind(json_text(&state))
                .bind(now)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "GlobalSettings"("id","pluginLastSeen") VALUES('global',$1) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen""#,
                )
                .bind(now)
                .execute(&mut *tx)
                .await?;

                tx.commit().await?;
            }
        }

        let mut guard = self
            .monitor_last_poll
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(check_instant);
        Ok(())
    }
}

fn populate_monitor_state(state: &mut Map<String, Value>, session_count: usize, now_str: &str) {
    state.insert("active".to_owned(), Value::Bool(true));
    state.insert("sessionCount".to_owned(), Value::from(session_count));
    state.insert("consecutiveErrors".to_owned(), Value::from(0));
    state.insert("lastPollAt".to_owned(), Value::String(now_str.to_owned()));
    state.insert("status".to_owned(), Value::String("ok".to_owned()));
    state.insert(
        "lastSuccessAt".to_owned(),
        Value::String(now_str.to_owned()),
    );
    state.insert("lastError".to_owned(), Value::Null);
    state.insert("lastErrorAt".to_owned(), Value::Null);
}
