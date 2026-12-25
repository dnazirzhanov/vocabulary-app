//! Around every request: refuse what can't be finished, log one line, shrink what is sent.

use crate::cx;
use crate::db::Usage;
use crate::error::{Error, busy};
use crate::log;
use crate::state::App;
use crate::wire::At;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use http_body_util::BodyExt;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

/// Smaller than this, shrinking saves nothing.
const WORTH_SHRINKING: u64 = 1024;
/// Most of the saving for a fraction of the time of the highest level.
const LEVEL: u32 = 5;
/// Held in memory to be shrunk; anything larger is sent as it is.
const MOST_SHRUNK: u64 = 8 * 1024 * 1024;

const SERVER_TIME: HeaderName = HeaderName::from_static("x-server-time");

/// Counts a request as under way until it is answered or given up on.
struct InFlight(App);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Relaxed);
    }
}

pub async fn around(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let settings = app.settings();
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let shrink = accepts_gzip(request.headers());
    let origin = request.headers().get(header::ORIGIN).cloned();
    let time = cx::now(&settings, request.headers()).ok();
    let usage = Arc::new(Usage::default());
    request.extensions_mut().insert(usage.clone());

    let counted = path.starts_with("/api/") && !path.starts_with("/api/health") && !path.starts_with("/api/test/");
    let allowed = origin.filter(|origin| listed(&settings.allowed_origins, origin));
    let preflight = method == Method::OPTIONS && request.headers().contains_key("access-control-request-method");
    let mut response = if preflight {
        StatusCode::OK.into_response()
    } else if settings.shadow && counted && method != Method::GET {
        Error::new(403, "shadow", "This server only looks").into_response()
    } else if counted {
        let guard = app.in_flight.fetch_add(1, Relaxed);
        let _under_way = InFlight(app.clone());
        if guard >= settings.max_requests_in_flight { busy().into_response() } else { next.run(request).await }
    } else {
        next.run(request).await
    };

    if shrink {
        response = shrunk(response).await;
    }
    let status = response.status().as_u16();
    let (queries, trips) = (usage.queries.load(Relaxed), usage.trips.load(Relaxed));
    let headers = response.headers_mut();
    if let Some(value) = time.and_then(|now| HeaderValue::from_str(&At(now).with_offset()).ok()) {
        headers.entry(SERVER_TIME).or_insert(value);
    }
    if let Some(origin) = allowed {
        cross_origin(headers, origin, preflight);
    }
    if !settings.production() {
        // For measuring screens and for tests; production keeps them in the log only.
        headers.entry("x-query-count").or_insert(queries.into());
        headers.insert("x-db-trips", trips.into());
        headers.entry("x-served-by").or_insert(HeaderValue::from_static("rust"));
    }
    if path.starts_with("/api/") {
        let ms = |micros: u64| (micros as f64 / 100.0).round() / 10.0;
        log::info(
            "request",
            &[
                ("method", method.as_str().into()),
                ("path", path.into()),
                ("status", status.into()),
                ("duration_ms", ms(started.elapsed().as_micros() as u64).into()),
                ("queries", queries.into()),
                ("trips", trips.into()),
                ("sql_ms", ms(usage.micros.load(Relaxed)).into()),
            ],
        );
    }
    response
}

fn listed(origins: &str, origin: &HeaderValue) -> bool {
    origins.split(',').any(|allowed| !allowed.trim().is_empty() && allowed.trim().as_bytes() == origin.as_bytes())
}

/// The Android app's pages are another origin (ADR 0063).
fn cross_origin(headers: &mut HeaderMap, origin: HeaderValue, preflight: bool) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    if preflight {
        let set = |headers: &mut HeaderMap, name, value| headers.insert(name, HeaderValue::from_static(value));
        set(headers, header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, PUT, PATCH, DELETE");
        set(headers, header::ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type, Authorization, X-Time-Zone, If-None-Match");
        // Asked once an hour instead of before every request.
        set(headers, header::ACCESS_CONTROL_MAX_AGE, "3600");
    } else {
        let exposed = HeaderValue::from_static("X-Server-Time, ETag");
        headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, exposed);
    }
}

pub fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("gzip"))
}

async fn shrunk(response: Response) -> Response {
    let headers = response.headers();
    let text = headers.get(header::CONTENT_TYPE).and_then(|kind| kind.to_str().ok()).is_some_and(|kind| {
        kind.starts_with("application/json") || (kind.starts_with("text/") && !kind.starts_with("text/event-stream"))
    });
    let size = axum::body::HttpBody::size_hint(response.body()).exact().unwrap_or(0);
    if !text || headers.contains_key(header::CONTENT_ENCODING) || !(WORTH_SHRINKING..=MOST_SHRUNK).contains(&size) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(whole) = body.collect().await.map(http_body_util::Collected::to_bytes) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(small) = gzip(&whole) else { return Response::from_parts(parts, Body::from(whole)) };
    parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    parts.headers.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(small))
}

fn gzip(whole: &Bytes) -> std::io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(whole.len() / 3), Compression::new(LEVEL));
    encoder.write_all(whole)?;
    encoder.finish()
}
