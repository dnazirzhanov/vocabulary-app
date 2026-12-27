//! The app's own errors, reported (ADR 0094): kept, so a failure on one device can be found and
//! fixed. A few an hour per learner; longer texts are cut.

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::post;
use serde::Deserialize;
use slovar_kit::input::Text;
use slovar_kit::limits::{HOUR, Limit};
use slovar_kit::{App, At, Body, Cx, Result, log};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().route("/api/client-errors", post(report))
}

const REPORTS: Limit = Limit {
    name: "client-errors",
    window: HOUR,
    code: "rate_limited",
    message: "Too many error reports; wait a while",
};

#[derive(Deserialize)]
struct ClientError {
    place: Text<0, 200>,
    name: Text<0, 200>,
    message: Text<0, 4000>,
    #[serde(default)]
    stack: Text<0, 8000>,
    #[serde(default)]
    build: Text<0, 200>,
}

pub fn cut(text: &str, most: usize) -> &str {
    text.char_indices().nth(most).map_or(text, |(end, _)| &text[..end])
}

async fn report(headers: HeaderMap, cx: Cx, Body(body): Body<ClientError>) -> Result<StatusCode> {
    cx.count(&REPORTS, 20)?;
    const SQL: &str = "INSERT INTO client_errors (id, user_id, at, place, name, message, stack, build, agent)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
    let agent = headers.get(header::USER_AGENT).and_then(|agent| agent.to_str().ok()).unwrap_or("");
    let (place, name) = (cut(&body.place, 80), cut(&body.name, 80));
    let (message, stack) = (cut(&body.message, 1000), cut(&body.stack, 4000));
    let (build, agent) = (cut(&body.build, 80), cut(agent, 200));
    cx.db
        .run(SQL, &[&Uuid::new_v4(), &cx.user.id, &At(cx.now), &place, &name, &message, &stack, &build, &agent])
        .await?;
    let fields = [("place", place.into()), ("name", name.into()), ("error", cut(message, 300).into())];
    log::warn("client error", &fields);
    Ok(StatusCode::NO_CONTENT)
}
