//! What tests change from outside: settings and the counted limits. Only with
//! `ENVIRONMENT=test`, which production refuses to be.

use crate::study::words;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use slovar_kit::{App, Error, Result, Settings};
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
    Router::new().route("/api/test/settings", post(change)).route("/api/test/reset", post(reset))
}

/// A fresh process, without starting one.
async fn reset(State(app): State<App>) -> Result<StatusCode> {
    app.limits.reset();
    app.keys.forget().await;
    words::forget_glossary();
    Ok(StatusCode::NO_CONTENT)
}
