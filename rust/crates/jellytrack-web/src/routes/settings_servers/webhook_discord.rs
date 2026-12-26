//! Monthly Discord newsletter dispatch and host-checked Jellyfin webhook endpoints.
//!
//! Mirrors Go's `internal/api/newsletter_discord.go`, `discordPost` in
//! `internal/api/admin_handlers.go`, and `internal/api/webhook_handlers.go`.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, SecondsFormat, Utc};
use jellytrack_auth::AuthenticatedPrincipal;
use jellytrack_core::requestip::PeerInfo;
use jellytrack_core::security::is_valid_discord_webhook;
use jellytrack_db::{Database, format_utc};
use jellytrack_plugin::events::PluginRequest;
use jellytrack_plugin::notifications::build_discord_client;
use jellytrack_stats::history::zapping_clause;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;
use url::Url;

use crate::audit::record_audit;
use crate::newsletter_access::{
    NEWSLETTER_POSTED_ACTION, newsletter_permissions, newsletter_posted_since,
};
use crate::responses::{excluded_libraries_clause, json_error, json_response, server_error};
use crate::state::AppState;

const MAX_DISCORD_POST_BODY_BYTES: usize = 16_384;
/// Standard users share one publication per period, so nobody can flood the channel.
const NEWSLETTER_POST_INTERVAL: ChronoDuration = ChronoDuration::hours(24);
const MAX_WEBHOOK_BODY_BYTES: usize = 1 << 20;

const FRENCH_MONTHS: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];

#[derive(Deserialize, Default)]
struct DiscordPostBody {
    #[serde(default)]
    content: String,
}

type MonthlyStatsBundle = (
    (i64, i64),
    Vec<(String, String, i64)>,
    Option<(String, i64)>,
);

/// Reads the watch totals, top three media and top viewer since `start`, ignoring
/// zapping.
async fn fetch_monthly_stats(
    db: &Database,
    start: DateTime<Utc>,
) -> Result<MonthlyStatsBundle, sqlx::Error> {
    let where_clause = format!(
        r#"p."startedAt">=? AND {} AND {}"#,
        zapping_clause("p"),
        excluded_libraries_clause(db.driver(), "m")
    );
    let media_join = r#"LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId""#;
    let totals_sql = db.bind(format!(
        r#"SELECT COALESCE(SUM(p."durationWatched"),0),COUNT(*) FROM "PlaybackHistory" p {media_join} WHERE {where_clause}"#
    ));
    let podium_sql = db.bind(format!(
        r#"SELECT COALESCE(m."title",'Média inconnu'),COALESCE(m."type",'Vidéo'),CAST(COALESCE(SUM(p."durationWatched"),0) AS BIGINT) FROM "PlaybackHistory" p {media_join} WHERE {where_clause} GROUP BY p."mediaId",m."title",m."type" ORDER BY SUM(p."durationWatched") DESC,p."mediaId" ASC LIMIT 3"#
    ));
    let top_user_sql = db.bind(format!(
        r#"SELECT COALESCE(u."username",'Utilisateur'),CAST(COALESCE(SUM(p."durationWatched"),0) AS BIGINT) FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" {media_join} WHERE {where_clause} GROUP BY p."userId",u."username" ORDER BY SUM(p."durationWatched") DESC,p."userId" ASC LIMIT 1"#
    ));

    match db {
        Database::Sqlite(pool) => {
            let since = format_utc(start);
            tokio::try_join!(
                sqlx::query_as(sqlx::AssertSqlSafe(&*totals_sql))
                    .bind(&since)
                    .fetch_one(pool),
                sqlx::query_as(sqlx::AssertSqlSafe(&*podium_sql))
                    .bind(&since)
                    .fetch_all(pool),
                sqlx::query_as(sqlx::AssertSqlSafe(&*top_user_sql))
                    .bind(&since)
                    .fetch_optional(pool),
            )
        }
        Database::Postgres(pool) => {
            tokio::try_join!(
                sqlx::query_as(sqlx::AssertSqlSafe(&*totals_sql))
                    .bind(start)
                    .fetch_one(pool),
                sqlx::query_as(sqlx::AssertSqlSafe(&*podium_sql))
                    .bind(start)
                    .fetch_all(pool),
                sqlx::query_as(sqlx::AssertSqlSafe(&*top_user_sql))
                    .bind(start)
                    .fetch_optional(pool),
            )
        }
    }
}

/// Computes the monthly Discord Rewind embed payload over the trailing 30 days.
#[allow(clippy::cast_precision_loss)]
pub async fn monthly_discord_payload(
    db: &Database,
    today: DateTime<Utc>,
) -> Result<Value, sqlx::Error> {
    let start = today - ChronoDuration::days(30);
    let ((duration, plays), podium_rows, top_user) = fetch_monthly_stats(db, start).await?;

    let podium: Vec<String> = podium_rows
        .into_iter()
        .enumerate()
        .map(|(idx, (title, kind, secs))| {
            format!(
                "{}. **{}** ({}) — *{:.1}h*",
                idx + 1,
                title,
                kind,
                (secs as f64) / 3600.0
            )
        })
        .collect();

    let (top_name, top_hours) = match top_user {
        Some((name, secs)) => (name, (secs as f64) / 3600.0),
        None => ("Aucun".to_owned(), 0.0),
    };

    let media_text = if podium.is_empty() {
        "Aucune lecture sur la période.".to_owned()
    } else {
        podium.join("\n")
    };

    let fmt_date = |dt: DateTime<Utc>| -> String {
        let month_idx = usize::try_from(dt.month().saturating_sub(1)).unwrap_or(0);
        let month_label = FRENCH_MONTHS.get(month_idx).copied().unwrap_or("janv.");
        format!("{:02} {} {}", dt.day(), month_label, dt.year())
    };

    Ok(json!({
        "username": "JellyTrack Rewind",
        "avatar_url": "https://raw.githubusercontent.com/maelmoreau21/JellyTrack/main/frontend/static/assets/icon.svg",
        "embeds": [{
            "title": "✨ JellyTrack Rewind — Bilan du Mois",
            "description": format!(
                "Voici le récapitulatif des 30 derniers jours ({} au {}) sur votre serveur multimédia !",
                fmt_date(start),
                fmt_date(today)
            ),
            "color": 11_164_867,
            "fields": [
                {
                    "name": "⏱️ Temps de Visionnage",
                    "value": format!("**{:.0} heures**", (duration as f64) / 3600.0),
                    "inline": true,
                },
                {
                    "name": "🎬 Lectures Totales",
                    "value": format!("**{plays} sessions**"),
                    "inline": true,
                },
                {
                    "name": "👑 Spectateur du Mois",
                    "value": format!("**{top_name}** ({top_hours:.0}h)"),
                    "inline": false,
                },
                {
                    "name": "🏆 Podium des Médias",
                    "value": media_text,
                    "inline": false,
                },
            ],
            "footer": { "text": "JellyTrack • Analyse & Statistiques pour Jellyfin" },
            "timestamp": today.to_rfc3339_opts(SecondsFormat::Secs, true),
        }],
    }))
}

/// Held until a publication is recorded, so two clicks cannot both pass the limit.
static PUBLISHING: Mutex<()> = Mutex::const_new(());

async fn stored_webhook_url(db: &Database) -> Option<String> {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(
            r#"SELECT "discordWebhookUrl" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(
            r#"SELECT "discordWebhookUrl" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten(),
    }
}

/// `POST /api/newsletter/discord-post` — dispatches either custom content or the monthly Rewind
/// embed to the configured Discord webhook.
pub async fn discord_post(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    body: Bytes,
) -> Response {
    if !newsletter_permissions(&state.db, &principal).await.post {
        return json_error(
            StatusCode::FORBIDDEN,
            "Diffusion réservée aux administrateurs.",
        );
    }
    let _publishing = PUBLISHING.lock().await;

    let mut input = if body.len() <= MAX_DISCORD_POST_BODY_BYTES {
        serde_json::from_slice::<DiscordPostBody>(&body).unwrap_or_default()
    } else {
        DiscordPostBody::default()
    };

    if !principal.is_admin() {
        // Standard users publish the computed recap, never a text of their own.
        input.content.clear();
        match newsletter_posted_since(&state.db, Utc::now() - NEWSLETTER_POST_INTERVAL).await {
            Ok(false) => {}
            Ok(true) => {
                return json_error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Le bilan a déjà été diffusé au cours des dernières 24 heures.",
                );
            }
            Err(_) => return server_error("Impossible de vérifier la dernière diffusion."),
        }
    }

    let Some(webhook_url) = stored_webhook_url(&state.db)
        .await
        .filter(|s| !s.trim().is_empty())
    else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Webhook Discord non configuré ou invalide. Vérifiez les Paramètres > Notifications.",
        );
    };
    if !is_valid_discord_webhook(&webhook_url) {
        return json_error(StatusCode::BAD_REQUEST, "Webhook Discord invalide.");
    }

    let payload = if input.content.trim().is_empty() {
        match monthly_discord_payload(&state.db, Utc::now()).await {
            Ok(p) => p,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de calculer le bilan mensuel.",
                );
            }
        }
    } else {
        json!({
            "content": input.content,
            "allowed_mentions": { "parse": [] },
        })
    };

    let Ok(client) = build_discord_client() else {
        return json_error(
            StatusCode::BAD_GATEWAY,
            "Échec de l'envoi du webhook Discord.",
        );
    };
    let send_res = client
        .post(webhook_url.trim())
        .header(CONTENT_TYPE, "application/json")
        .json(&payload)
        .send()
        .await;

    match send_res {
        Ok(resp) if !resp.status().is_client_error() && !resp.status().is_server_error() => {
            record_audit(
                &state,
                Some(&principal),
                NEWSLETTER_POSTED_ACTION,
                None,
                None,
            )
            .await;
            json_response(
                StatusCode::OK,
                &json!({
                    "success": true,
                    "message": "Bilan mensuel diffusé avec succès sur Discord !",
                }),
            )
        }
        _ => json_error(
            StatusCode::BAD_GATEWAY,
            "Échec de l'envoi du webhook Discord.",
        ),
    }
}

/// `GET /api/webhook/jellyfin` — delegates reachability probe to `PluginHandler`.
pub async fn jellyfin_webhook_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let req = PluginRequest::from_http(&Method::GET, &headers, PeerInfo::default(), Vec::new());
    state.plugin.handle_request(req).await.into_axum_response()
}

/// `OPTIONS /api/webhook/jellyfin` — delegates CORS preflight to `PluginHandler`.
pub async fn jellyfin_webhook_options(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let req = PluginRequest::from_http(&Method::OPTIONS, &headers, PeerInfo::default(), Vec::new());
    state.plugin.handle_request(req).await.into_axum_response()
}

/// `POST /api/webhook/jellyfin` — validates `ALLOWED_JELLYFIN_HOSTS` (fallback `JELLYFIN_URL`),
/// content-type, payload size, and payload server host, then forwards to `PluginHandler`.
pub async fn jellyfin_webhook_post(
    State(state): State<AppState>,
    peer: Option<Extension<PeerInfo>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let allowed_hosts = resolve_allowed_webhook_hosts();
    if allowed_hosts.is_empty() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Webhook disabled: ALLOWED_JELLYFIN_HOSTS is empty.",
        );
    }

    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map_or_default(str::to_ascii_lowercase);
    if !ct.contains("application/json") {
        return json_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported content type. Expected application/json.",
        );
    }

    if body.len() > MAX_WEBHOOK_BODY_BYTES {
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "Payload too large.");
    }

    let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload.");
    };

    let server_url_candidate = resolve_webhook_server_url(&payload);
    if server_url_candidate.is_empty() {
        return json_error(
            StatusCode::FORBIDDEN,
            "Forbidden webhook source: missing or invalid payload server URL.",
        );
    }

    let Ok(parsed) = Url::parse(&server_url_candidate) else {
        return json_error(
            StatusCode::FORBIDDEN,
            "Forbidden webhook source: missing or invalid payload server URL.",
        );
    };
    let Some(host) = parsed
        .host_str()
        .map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase())
        .filter(|h| !h.is_empty())
    else {
        return json_error(
            StatusCode::FORBIDDEN,
            "Forbidden webhook source: missing or invalid payload server URL.",
        );
    };

    if !allowed_hosts.iter().any(|allowed| allowed == &host) {
        return json_error(StatusCode::FORBIDDEN, "Forbidden webhook source host.");
    }

    let peer = peer.map_or_default(|Extension(peer)| peer);
    let req = PluginRequest::from_http(&Method::POST, &headers, peer, body.to_vec());
    state.plugin.handle_request(req).await.into_axum_response()
}

fn resolve_allowed_webhook_hosts() -> Vec<String> {
    let mut env_raw = std::env::var("ALLOWED_JELLYFIN_HOSTS")
        .ok()
        .map_or_default(|s| s.trim().to_owned());
    if env_raw.is_empty()
        && let Ok(jf_url) = std::env::var("JELLYFIN_URL")
        && let Ok(parsed) = Url::parse(jf_url.trim())
        && let Some(host) = parsed.host_str()
        && !host.is_empty()
    {
        host.trim_matches(['[', ']']).clone_into(&mut env_raw);
    }
    env_raw
        .split(',')
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| !entry.is_empty())
        .collect()
}

fn resolve_webhook_server_url(payload: &Map<String, Value>) -> String {
    let keys = ["serverUrl", "ServerUrl", "url", "Url"];
    for key in keys {
        if let Some(val) = payload.get(key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    for parent_key in ["server", "Server"] {
        if let Some(obj) = payload.get(parent_key).and_then(Value::as_object) {
            for key in keys {
                if let Some(val) = obj.get(key).and_then(Value::as_str) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return trimmed.to_owned();
                    }
                }
            }
        }
    }
    String::new()
}
