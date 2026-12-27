//! What tests change from outside: settings and the counted limits. Only with
//! `ENVIRONMENT=test`, which production refuses to be.

use crate::speaking::queue;
use crate::study::words;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use jiff::Timestamp;
use slovar_kit::{App, At, Error, Result, Settings};
use std::collections::HashMap;
use std::sync::Arc;

pub fn routes(app: &App) -> Router<App> {
    let first: Arc<Settings> = app.settings();
    // The settings it started with, and these on top of them.
    let change = move |State(app): State<App>, Json(changes): Json<HashMap<String, String>>| {
        let first = first.clone();
        async move {
            app.change_settings(first.with(&changes).map_err(Error::internal)?);
            Ok::<_, Error>(StatusCode::NO_CONTENT)
        }
    };
    Router::new()
        .route("/api/test/settings", post(change))
        .route("/api/test/reset", post(reset))
        .route("/api/test/speaking/work", post(assess_next))
        .route("/api/test/speaking/recover", post(recover))
}

#[derive(serde::Deserialize)]
struct Which {
    /// This job, whoever took it; else the next one due.
    job: Option<uuid::Uuid>,
}

/// One turn of the work that otherwise goes on by itself.
async fn assess_next(State(app): State<App>, Json(which): Json<Which>) -> Result<Json<bool>> {
    Ok(Json(queue::work(&app, Timestamp::now(), which.job).await?))
}

async fn recover(State(app): State<App>) -> Result<Json<u64>> {
    Ok(Json(queue::recover(&app.db().await?, At(Timestamp::now())).await?))
}

/// A fresh process, without starting one.
async fn reset(State(app): State<App>) -> Result<StatusCode> {
    app.limits.reset();
    app.keys.forget().await;
    words::forget_glossary();
    Ok(StatusCode::NO_CONTENT)
}
