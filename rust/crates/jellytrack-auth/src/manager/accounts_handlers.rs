//! Personal linked-accounts HTTP handlers (`/api/me/accounts*`).

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;

use crate::accounts::{
    LinkedAccountView, create_account_proof, link_account, linked_accounts, unlink_account,
};
use crate::error::AuthError;
use crate::identity::resolve_account;
use crate::manager::{AuthManager, AuthenticatedPrincipal, json_response};

const MAX_LINK_BODY_BYTES: usize = 2048;

#[derive(Deserialize)]
struct LinkAccountInput {
    #[serde(default)]
    code: String,
}

pub(crate) async fn handle_linked_accounts(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    let Ok(accounts) = linked_accounts(&m.db, &principal).await else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Compte Jellyfin vérifiable requis."}),
        );
    };
    let Ok(current) = resolve_account(&m.db, &principal).await else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Compte indisponible."}),
        );
    };
    let result: Vec<LinkedAccountView> = accounts
        .into_iter()
        .map(|a| LinkedAccountView {
            current: a.id == current.id,
            id: a.id,
            server_id: a.server_id,
            username: a.username,
            server_name: a.server_name,
        })
        .collect();
    json_response(StatusCode::OK, json!({"accounts": result}))
}

pub(crate) async fn handle_account_proof(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    match create_account_proof(&m.db, &principal).await {
        Ok(proof) => json_response(StatusCode::OK, proof),
        Err(AuthError::SessionNotRecent | AuthError::AccountNotFound) => json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Reconnectez-vous à ce compte depuis moins de dix minutes."}),
        ),
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Association indisponible."}),
        ),
    }
}

pub(crate) async fn handle_link_account(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    req: Request,
) -> Response {
    let Ok(body_bytes) = axum::body::to_bytes(req.into_body(), MAX_LINK_BODY_BYTES).await else {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "Code invalide."}));
    };
    let Ok(input) = serde_json::from_slice::<LinkAccountInput>(&body_bytes) else {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "Code invalide."}));
    };

    match link_account(&m.db, &principal, &input.code).await {
        Ok(()) => json_response(StatusCode::OK, json!({"linked": true})),
        Err(AuthError::SessionNotRecent | AuthError::AccountNotFound) => json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Reconnectez-vous avant d’associer un compte."}),
        ),
        Err(AuthError::InvalidLinkProof(msg)) => {
            json_response(StatusCode::BAD_REQUEST, json!({"error": msg}))
        }
        Err(AuthError::LinkConflict(msg)) => {
            json_response(StatusCode::CONFLICT, json!({"error": msg}))
        }
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Association indisponible."}),
        ),
    }
}

pub(crate) async fn handle_unlink_account(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    Path(target_id): Path<String>,
) -> Response {
    match unlink_account(&m.db, &principal, &target_id).await {
        Ok(()) => json_response(StatusCode::OK, json!({"unlinked": true})),
        Err(AuthError::SessionNotRecent | AuthError::AccountNotFound) => json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Reconnectez-vous avant de dissocier un compte."}),
        ),
        Err(AuthError::LinkNotFound) => json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "Compte associé introuvable."}),
        ),
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Dissociation indisponible."}),
        ),
    }
}
