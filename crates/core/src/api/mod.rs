pub mod auth;
mod chats;
mod health;
mod messages;
mod models;
mod projects;
mod providers;
mod settings;
mod static_files;
mod util;

use axum::middleware;
use axum::routing::{get, post, put};
use axum::Router;

use crate::state::AppState;

/// Builds the full application router (health, auth, and every protected
/// resource route) plus the SPA fallback for non-API paths.
pub fn router(state: AppState) -> Router {
    let public = Router::new()
        .route("/health", get(health::health))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/status", get(auth::status));

    let protected = Router::new()
        .route("/settings", get(settings::get_all))
        .route("/settings/{key}", put(settings::put))
        .route("/providers", get(providers::list).post(providers::create))
        .route(
            "/providers/{id}",
            get(providers::get)
                .patch(providers::patch)
                .delete(providers::delete),
        )
        .route(
            "/providers/{id}/remote-models",
            get(providers::remote_models),
        )
        .route("/models", get(models::list).post(models::create))
        .route(
            "/models/{id}",
            get(models::get).patch(models::patch).delete(models::delete),
        )
        .route("/models/{id}/probe", post(models::probe))
        .route("/projects", get(projects::list).post(projects::create))
        .route(
            "/projects/{id}",
            get(projects::get)
                .patch(projects::patch)
                .delete(projects::delete),
        )
        .route(
            "/projects/{id}/chats",
            get(chats::list_for_project).post(chats::create),
        )
        .route(
            "/chats/{id}",
            get(chats::get).patch(chats::patch).delete(chats::delete),
        )
        .route(
            "/chats/{id}/messages",
            get(messages::list).post(messages::create),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    let api = Router::new().merge(public).merge(protected);

    Router::new()
        .nest("/api", api)
        .fallback(static_files::fallback)
        .with_state(state)
}
