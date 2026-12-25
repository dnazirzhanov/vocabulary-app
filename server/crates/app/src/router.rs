//! Every route: one line a feature. What no feature answers goes to the Python app while it is
//! still there (docs/rust/cutover.md), then to the web app's files.

use crate::{files, testing};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router, middleware};
use serde_json::{Value, json};
use slovar_kit::settings::Environment;
use slovar_kit::{App, Error, Result, http, legacy};

/// Larger bodies are for the routes that take them (recordings), which say so themselves.
const MOST_BYTES: usize = 2 * 1024 * 1024;

pub fn router(app: App) -> Router {
    let mut routes = Router::new()
        .route("/api/health/live", get(live))
        .route("/api/health/ready", get(ready))
        .merge(crate::account::routes())
        .merge(crate::card_reports::routes())
        .merge(crate::decks::routes())
        .merge(crate::groups::routes())
        .merge(crate::internal::routes())
        .merge(crate::me::routes())
        .merge(crate::mentor::routes())
        .merge(crate::promise::routes())
        .merge(crate::push::routes())
        .merge(crate::reading::routes())
        .merge(crate::reports::routes())
        .merge(crate::schedule::routes())
        .merge(crate::shadowing::routes())
        .merge(crate::speaking::routes())
        .merge(crate::study::routes())
        .merge(crate::sync::routes())
        .merge(crate::tasks::routes())
        .merge(crate::voice::routes())
        .merge(crate::writing::routes());
    if app.settings().environment == Environment::Test {
        routes = routes.merge(testing::routes(&app));
    }
    routes
        .fallback(elsewhere)
        .method_not_allowed_fallback(not_that_way)
        .layer(DefaultBodyLimit::max(MOST_BYTES))
        .layer(middleware::from_fn_with_state(app.clone(), http::around))
        .with_state(app)
}

async fn elsewhere(State(app): State<App>, request: Request) -> Response {
    let settings = app.settings();
    match settings.web_dist.as_deref() {
        Some(dist) if !request.uri().path().starts_with("/api/") => files::serve(dist, request).await,
        _ => legacy::pass_on(State(app), request).await.into_response(),
    }
}

async fn not_that_way(State(app): State<App>, request: Request) -> Response {
    match app.settings().legacy_url {
        Some(_) => elsewhere(State(app), request).await,
        None => Error::new(405, "method_not_allowed", "Method Not Allowed").into_response(),
    }
}

async fn live() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

async fn ready(State(app): State<App>) -> Result<Json<Value>> {
    let asked = async { app.db().await?.value::<i32>("SELECT 1", &[]).await };
    asked.await.map_err(|_| Error::new(503, "database_unavailable", "Database is not reachable"))?;
    Ok(Json(json!({"status": "ok", "database": "ok"})))
}
