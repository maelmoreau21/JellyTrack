//! Server connection status tracking (`ServerConnectionState` upsert).

use chrono::Utc;

use crate::bind::bind_query;
use crate::error::{DbError, DbResult};
use crate::pool::Database;
use crate::time::format_utc;

const UPSERT_SERVER_CONNECTION_SQL: &str = concat!(
    r#"INSERT INTO "ServerConnectionState""#,
    r#"("serverId","status","lastAttemptAt","lastConnectedAt","latencyMs") "#,
    r#"VALUES(?,?,?,?,?) "#,
    r#"ON CONFLICT("serverId") DO UPDATE SET "#,
    r#""status"=excluded."status","#,
    r#""lastAttemptAt"=excluded."lastAttemptAt","#,
    r#""lastConnectedAt"=COALESCE(excluded."lastConnectedAt","ServerConnectionState"."lastConnectedAt"),"#,
    r#""latencyMs"=COALESCE(excluded."latencyMs","ServerConnectionState"."latencyMs")"#
);

/// Upserts the connection status for `server_id`.
///
/// Failed attempts (`online == false`) preserve the previous `lastConnectedAt`
/// and `latencyMs` values when `latency_ms` is `None`.
pub async fn record_server_connection(
    db: &Database,
    server_id: &str,
    online: bool,
    latency_ms: Option<i64>,
) -> DbResult<()> {
    let status = if online { "online" } else { "offline" };
    let now = format_utc(Utc::now());
    let connected: Option<&str> = online.then_some(now.as_str());
    let query = bind_query(UPSERT_SERVER_CONNECTION_SQL, db.driver());

    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*query))
                .bind(server_id)
                .bind(status)
                .bind(&now)
                .bind(connected)
                .bind(latency_ms)
                .execute(pool)
                .await
                .map_err(|err| DbError::operation("record server connection", err))?;
        }
        Database::Postgres(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*query))
                .bind(server_id)
                .bind(status)
                .bind(&now)
                .bind(connected)
                .bind(latency_ms)
                .execute(pool)
                .await
                .map_err(|err| DbError::operation("record server connection", err))?;
        }
    }

    Ok(())
}
