//! What only the scheduler asks for, with the shared secret; to anyone else it does not exist.

use crate::cleanup::{self, Cleaned};
use crate::mentor::metrics::{self, Week};
use crate::push::reminders::{self, Sent};
use axum::extract::{FromRequestParts, State};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use jiff::Timestamp;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use slovar_kit::input::Query;
use slovar_kit::{App, Error, Result, cx};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/internal/cleanup", post(clean_up))
        .route("/api/internal/reminders", post(send_reminders))
        .route("/api/internal/mentor-metrics", get(mentor_metrics))
}

/// The scheduler, and the moment it asks at.
pub struct Scheduler(pub Timestamp);

impl FromRequestParts<App> for Scheduler {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let settings = app.settings();
        // Compared as digests: how long it takes says nothing about how much was right.
        let digest = |text: &[u8]| Sha256::digest(text);
        let sent = |headers: &HeaderMap| headers.get("x-reminders-token").map(|token| digest(token.as_bytes()));
        match settings.reminders_token.as_deref() {
            Some(secret) if sent(&parts.headers) == Some(digest(secret.as_bytes())) => {
                Ok(Self(cx::now(&settings, &parts.headers)?))
            }
            _ => Err(Error::missing("not_found", "Not Found")),
        }
    }
}

/// Every night: old answers give way (ADR 0044). If it stops short of finished, the next run
/// carries on.
async fn clean_up(Scheduler(now): Scheduler, State(app): State<App>) -> Result<Json<Cleaned>> {
    Ok(Json(cleanup::clean_up(&app, &app.db().await?, now).await?))
}

/// Every hour: each learner's own clock decides who gets what (ADR 0042).
async fn send_reminders(Scheduler(now): Scheduler, State(app): State<App>) -> Result<Json<Sent>> {
    Ok(Json(reminders::send_all(&app, now).await?))
}

#[derive(Deserialize)]
struct Weeks {
    weeks: Option<i64>,
}

/// Whether the mentor works, week by week (ADR 0078).
async fn mentor_metrics(
    Scheduler(now): Scheduler,
    State(app): State<App>,
    Query(asked): Query<Weeks>,
) -> Result<Json<Vec<Week>>> {
    Ok(Json(metrics::weekly(&app.db().await?, now, asked.weeks.unwrap_or(4)).await?))
}
