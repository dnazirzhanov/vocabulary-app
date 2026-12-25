//! The built web app: the same origin as the API, so no CORS. Files are sent already shrunk
//! (`.br` and `.gz` beside them, made when the image is built), so serving costs no work.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};

/// Built files carry a hash of their content in the name: they never change.
const FOREVER: &str = "public, max-age=31536000, immutable";
/// Recorded audio changes only when it is made again.
const A_WEEK: &str = "public, max-age=604800";
/// The page itself, the service worker, manifests: asked on every visit, «not modified» mostly.
const ALWAYS_CHECK: &str = "no-cache";

pub async fn serve(dist: &str, request: Request) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = request.uri().path().trim_start_matches('/');
    let root = Path::new(dist);
    let kept = if path.starts_with("assets/") {
        FOREVER
    } else if path.starts_with("audio/") || path.starts_with("icons/") {
        A_WEEK
    } else {
        ALWAYS_CHECK
    };
    if let Some(file) = inside(root, path) {
        if let Some(response) = send(&file, kept, request.headers()).await {
            return response;
        }
        if path.starts_with("assets/") {
            // Gone with an older build: never the page in its place.
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    // Every other path is a screen of the app.
    let page = send(&root.join("index.html"), ALWAYS_CHECK, request.headers()).await;
    page.unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
}

/// The file a path names, never one outside the folder.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let name = percent_decoded(path)?;
    let plain = Path::new(&name).components().all(|part| matches!(part, Component::Normal(_)));
    (plain && !name.is_empty() && !name.contains('\0')).then(|| root.join(name))
}

fn percent_decoded(path: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let (high, low) = (rest.next()?, rest.next()?);
            let digit = |byte: u8| (byte as char).to_digit(16);
            bytes.push((digit(high)? * 16 + digit(low)?) as u8);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

async fn send(path: &Path, kept: &'static str, asked: &HeaderMap) -> Option<Response> {
    let about = fs::metadata(path).await.ok().filter(|about| about.is_file())?;
    let changed = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let tag = HeaderValue::from_str(&format!("\"{changed:x}-{:x}\"", about.len())).ok()?;
    let mut headers = HeaderMap::new();
    headers.insert(header::ETAG, tag.clone());
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(kept));
    if asked.get(header::IF_NONE_MATCH) == Some(&tag) {
        return Some((StatusCode::NOT_MODIFIED, headers).into_response());
    }
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind(path)));

    let accepts = asked.get(header::ACCEPT_ENCODING).and_then(|value| value.to_str().ok()).unwrap_or("");
    for (encoding, extension) in [("br", "br"), ("gzip", "gz")] {
        if accepts.contains(encoding)
            && let Ok(file) = File::open(with_extension(path, extension)).await
        {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
            headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            let size = file.metadata().await.ok()?.len();
            return Some(stream(StatusCode::OK, headers, file, size));
        }
    }
    let mut file = File::open(path).await.ok()?;
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    // Safari plays audio only from a server that sends parts.
    let range = asked.get(header::RANGE).and_then(|range| part(range.to_str().ok()?, about.len()));
    match range {
        None => Some(stream(StatusCode::OK, headers, file, about.len())),
        Some(Err(())) => {
            headers.insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{}", about.len())).ok()?);
            Some((StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response())
        }
        Some(Ok((first, last))) => {
            file.seek(SeekFrom::Start(first)).await.ok()?;
            let said = format!("bytes {first}-{last}/{}", about.len());
            headers.insert(header::CONTENT_RANGE, HeaderValue::from_str(&said).ok()?);
            Some(stream(StatusCode::PARTIAL_CONTENT, headers, file, last - first + 1))
        }
    }
}

fn with_extension(path: &Path, extension: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    name.into()
}

fn stream(status: StatusCode, mut headers: HeaderMap, file: File, size: u64) -> Response {
    headers.insert(header::CONTENT_LENGTH, size.into());
    let chunks = futures_util::stream::try_unfold(file.take(size), |mut file| async move {
        let mut chunk = Vec::with_capacity(64 * 1024);
        let read = file.read_buf(&mut chunk).await?;
        Ok::<_, std::io::Error>((read > 0).then_some((chunk, file)))
    });
    (status, headers, Body::from_stream(chunks)).into_response()
}

/// `bytes=first-last` of a file, both included; `None` for a header to be ignored, `Err` for a
/// part past its end.
pub fn part(range: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let (first, last) = if first.is_empty() {
        (size.saturating_sub(last.parse::<u64>().ok()?), size.saturating_sub(1))
    } else {
        let last = if last.is_empty() { u64::MAX } else { last.parse().ok()? };
        (first.parse().ok()?, last.min(size.saturating_sub(1)))
    };
    Some(if first < size && first <= last { Ok((first, last)) } else { Err(()) })
}

fn kind(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_never_leaves_the_folder() {
        let root = Path::new("/dist");
        assert_eq!(inside(root, "audio/a%20b.mp3"), Some(PathBuf::from("/dist/audio/a b.mp3")));
        for path in ["", "../secret", "a/../../secret", "%2e%2e/secret", "/etc/passwd", "%00", "a%2"] {
            assert_eq!(inside(root, path), None, "{path}");
        }
    }

    #[test]
    fn a_part_of_a_file() {
        assert_eq!(part("bytes=0-1", 10), Some(Ok((0, 1))));
        assert_eq!(part("bytes=4-", 10), Some(Ok((4, 9))));
        assert_eq!(part("bytes=-3", 10), Some(Ok((7, 9))));
        assert_eq!(part("bytes=0-99", 10), Some(Ok((0, 9))));
        assert_eq!(part("bytes=10-", 10), Some(Err(())));
        assert_eq!(part("lines=1-2", 10), None);
    }
}
