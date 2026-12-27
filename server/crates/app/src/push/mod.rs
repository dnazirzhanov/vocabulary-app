//! Notifications on the learner's phone by Web Push (ADR 0031, 0042): the browser's push service
//! delivers them, so there is no account to keep and no e-mail.

pub mod reminders;
mod send;

use crate::me::remember_zone;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use slovar_kit::input::Text;
use slovar_kit::{App, At, Body, Cx, Error, Result};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().route("/api/push/key", get(key)).route("/api/push/subscriptions", post(subscribe).delete(unsubscribe))
}

#[derive(Serialize)]
struct Key {
    /// For the browser's `pushManager.subscribe`; `None`: no reminders here.
    public_key: Option<String>,
}

async fn key(State(app): State<App>) -> Json<Key> {
    Json(Key { public_key: app.settings().vapid_public_key.clone() })
}

/// A browser's `PushSubscription`, as its `toJSON()` gives it.
#[derive(Deserialize)]
struct Device {
    endpoint: Endpoint,
    keys: Keys,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    p256dh: Text<1, 128>,
    auth: Text<1, 64>,
}

#[derive(Deserialize)]
#[serde(try_from = "Text<1, 1024>")]
struct Endpoint(String);

impl TryFrom<Text<1, 1024>> for Endpoint {
    type Error = &'static str;
    fn try_from(url: Text<1, 1024>) -> Result<Self, &'static str> {
        if url.starts_with("https://") { Ok(Self(url.into_inner())) } else { Err("an https address") }
    }
}

/// This device gets notifications, by the learner's own clock. One learner a device: the last to
/// turn them on.
async fn subscribe(mut cx: Cx, Body(device): Body<Device>) -> Result<StatusCode> {
    const SQL: &str = "INSERT INTO push_subscriptions (id, user_id, endpoint, p256dh, auth, created_at)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (endpoint) DO UPDATE SET user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth";
    if cx.settings.vapid_public_key.is_none() {
        return Err(unavailable());
    }
    remember_zone(&mut cx).await?;
    let (id, keys) = (Uuid::new_v4(), &device.keys);
    let params: [slovar_kit::db::Param<'_>; 6] =
        [&id, &cx.user.id, &device.endpoint.0, &&*keys.p256dh, &&*keys.auth, &At(cx.now)];
    cx.db.run(SQL, &params).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gone {
    endpoint: Text<0, 1024>,
}

async fn unsubscribe(cx: Cx, Body(gone): Body<Gone>) -> Result<StatusCode> {
    const SQL: &str = "DELETE FROM push_subscriptions WHERE endpoint = $1 AND user_id = $2";
    cx.db.run(SQL, &[&&*gone.endpoint, &cx.user.id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn unavailable() -> Error {
    Error::new(503, "reminders_unavailable", "Reminders are not set up on this server")
}
