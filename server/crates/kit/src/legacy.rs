//! The way over (docs/rust/cutover.md): what Rust doesn't answer yet goes to the Python app, whole
//! and unchanged. Without `LEGACY_URL` it is a plain 404.

use crate::error::{Error, Result};
use crate::state::App;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, Response};

/// Between two machines, never passed on.
const HOP: [HeaderName; 5] = [
    axum::http::header::CONNECTION,
    axum::http::header::HOST,
    axum::http::header::TRANSFER_ENCODING,
    axum::http::header::CONTENT_LENGTH,
    axum::http::header::UPGRADE,
];

pub async fn pass_on(State(app): State<App>, request: Request) -> Result<Response<Body>> {
    let settings = app.settings();
    let Some(base) = settings.legacy_url.as_deref() else {
        return Err(Error::missing("not_found", "Not Found"));
    };
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());
    let answer = app
        .web
        .request(parts.method, format!("{}{path}", base.trim_end_matches('/')))
        .headers(passable(&parts.headers))
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await?;
    let mut response = Response::new(Body::empty());
    *response.status_mut() = answer.status();
    *response.headers_mut() = passable(answer.headers());
    response.headers_mut().insert("x-served-by", axum::http::HeaderValue::from_static("legacy"));
    *response.body_mut() = Body::from_stream(answer.bytes_stream());
    Ok(response)
}

fn passable(headers: &HeaderMap) -> HeaderMap {
    headers.iter().filter(|(name, _)| !HOP.contains(name)).map(|(n, v)| (n.clone(), v.clone())).collect()
}
