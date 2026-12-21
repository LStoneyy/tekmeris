mod assets;
pub mod auth;
mod bibliography;
mod chats;
mod docs;
mod health;
mod laws;
mod learning;
mod literature;
mod messages;
mod models;
mod projects;
mod providers;
mod recipes;
mod retrieval;
mod settings;
mod sources;
mod static_files;
mod util;
mod web;
mod zotero;

use axum::extract::DefaultBodyLimit;
use axum::http::{header, Method};
use axum::middleware;
use axum::routing::{get, post, put};
use axum::Router;
use tower_http::cors::{AllowOrigin, CorsLayer};

/// Body size limit for the source upload route; every other route keeps
/// axum's default (2 MiB).
const UPLOAD_BODY_LIMIT: usize = 100 * 1024 * 1024;

use crate::state::AppState;

/// Builds the CORS layer for `origins`. Only exactly these origins are
/// allowed, no credentials are sent, and `OPTIONS` preflights are answered
/// by this layer itself before anything else (notably the auth
/// middleware) ever sees the request.
fn cors_layer(origins: &[String]) -> CorsLayer {
    let allowed: Vec<_> = origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
}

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
        .route("/settings/search/test", post(settings::test_search))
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
        .route("/chats/{id}/cancel", post(messages::cancel))
        .route("/messages/{id}/tool-runs", get(messages::tool_runs))
        .route("/recipes", get(recipes::list))
        .route(
            "/chats/{id}/recipes/literature_review",
            post(recipes::literature_review),
        )
        .route(
            "/chats/{id}/recipes/thesis_scaffold",
            post(recipes::thesis_scaffold),
        )
        .route(
            "/chats/{id}/recipes/slides_from_outline",
            post(recipes::slides_from_outline),
        )
        .route(
            "/chats/{id}/recipes/invoice_items_research",
            post(recipes::invoice_items_research),
        )
        .route(
            "/projects/{id}/sources",
            get(sources::list_for_project)
                .post(sources::create)
                .layer(DefaultBodyLimit::max(UPLOAD_BODY_LIMIT)),
        )
        .route(
            "/sources/{id}",
            get(sources::get)
                .patch(sources::patch)
                .delete(sources::delete),
        )
        .route("/sources/{id}/reingest", post(sources::reingest))
        .route("/laws", get(laws::list))
        .route("/projects/{id}/sources/law", post(laws::create_law_source))
        .route("/sources/{id}/refresh-law", post(laws::refresh_law))
        .route("/projects/{id}/web-search", post(web::web_search))
        .route("/projects/{id}/sources/web", post(web::create_web_source))
        .route("/literature/search", post(literature::search))
        .route("/projects/{id}/literature/import", post(literature::import))
        .route("/sources/{id}/chunks", get(sources::list_chunks))
        .route("/sources/{id}/file", get(sources::file))
        .route("/chunks/{id}", get(sources::get_chunk))
        .route("/projects/{id}/search", post(retrieval::search))
        .route("/retrieval/status", get(retrieval::status))
        .route("/retrieval/reindex", post(retrieval::reindex))
        .route("/zotero/status", get(zotero::status))
        .route("/zotero/search", get(zotero::search))
        .route("/projects/{id}/zotero/import", post(zotero::import))
        .route("/projects/{id}/bibliography", get(bibliography::get))
        .route("/projects/{id}/bibliography.bib", get(bibliography::bibtex))
        .route(
            "/projects/{id}/notes",
            get(learning::list_notes).post(learning::create_note),
        )
        .route(
            "/notes/{id}",
            get(learning::get_note)
                .patch(learning::patch_note)
                .delete(learning::delete_note),
        )
        .route(
            "/projects/{id}/cards",
            get(learning::list_cards).post(learning::create_card),
        )
        .route(
            "/cards/{id}",
            get(learning::get_card)
                .patch(learning::patch_card)
                .delete(learning::delete_card),
        )
        .route("/projects/{id}/cards/stats", get(learning::card_stats))
        .route("/cards/{id}/review", post(learning::review_card))
        .route("/cards/{id}/preview", get(learning::preview_card))
        .route("/projects/{id}/quizzes", get(learning::list_quizzes))
        .route(
            "/quizzes/{id}",
            get(learning::get_quiz).delete(learning::delete_quiz),
        )
        .route(
            "/projects/{id}/learn/summary",
            post(learning::generate_summary),
        )
        .route(
            "/projects/{id}/learn/flashcards",
            post(learning::generate_flashcards),
        )
        .route("/projects/{id}/learn/quiz", post(learning::generate_quiz))
        .route(
            "/projects/{id}/assets",
            get(assets::list_for_project).post(assets::create),
        )
        .route("/projects/{id}/slides", post(assets::create_slides))
        .route(
            "/assets/{id}",
            get(assets::get).patch(assets::patch).delete(assets::delete),
        )
        .route("/assets/{id}/versions", post(assets::add_version))
        .route(
            "/assets/{id}/versions/{version}/source",
            get(assets::get_source),
        )
        .route(
            "/assets/{id}/versions/{version}/output",
            get(assets::get_output),
        )
        .route(
            "/assets/{id}/versions/{version}/preview/{n}",
            get(assets::get_preview),
        )
        .route("/docs/status", get(docs::status))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    let api = Router::new().merge(public).merge(protected);

    let cors_origins = state.cors_origins.clone();

    let app = Router::new()
        .nest("/api", api)
        .fallback(static_files::fallback)
        .with_state(state);

    if cors_origins.is_empty() {
        app
    } else {
        app.layer(cors_layer(&cors_origins))
    }
}
