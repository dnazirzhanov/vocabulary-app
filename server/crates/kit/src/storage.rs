//! Recordings and made audio: a private Supabase bucket in production, a folder in development.
//! Nothing here holds a database connection: give it back first (`Cx::outside`).

use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::App;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::json;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub struct Storage {
    web: reqwest::Client,
    place: Place,
}

enum Place {
    Folder(PathBuf),
    Bucket { base: String, key: String, bucket: String },
}

const WAITS: Duration = Duration::from_secs(30);

fn failed(what: &'static str, answer: Result<reqwest::Response, reqwest::Error>) -> Result<reqwest::Response> {
    let answer = answer.map_err(|_| Error::new(502, what, "The audio storage did not answer"))?;
    match answer.status().as_u16() {
        404 => Err(Error::missing("audio_not_found", "Audio file not found")),
        400.. => Err(Error::new(502, what, format!("The audio storage answered {}", answer.status()))),
        _ => Ok(answer),
    }
}

impl Storage {
    pub fn of(app: &App, settings: &Settings) -> Result<Self> {
        let place = if settings.speaking_storage_mode == "supabase" {
            let set_up = settings.supabase_base().zip(settings.supabase_secret_key.clone());
            let missing = || Error::new(503, "storage_misconfigured", "The audio storage is not set up");
            let (base, key) = set_up.ok_or_else(missing)?;
            Place::Bucket { base, key, bucket: settings.speaking_audio_bucket.clone() }
        } else {
            Place::Folder(PathBuf::from(&settings.speaking_audio_dir))
        };
        Ok(Self { web: app.web.clone(), place })
    }

    /// Writes a file, over one already there.
    pub async fn put(&self, path: &str, content: Bytes, kind: &str) -> Result<()> {
        match &self.place {
            Place::Folder(root) => {
                let file = inside(root, path)?;
                if let Some(folder) = file.parent() {
                    tokio::fs::create_dir_all(folder).await?;
                }
                Ok(tokio::fs::write(file, content).await?)
            }
            Place::Bucket { base, key, bucket } => {
                let request = self.web.post(format!("{base}/storage/v1/object/{bucket}/{path}"));
                let request = request.bearer_auth(key).header("content-type", kind).header("x-upsert", "true");
                failed("storage_upload_failed", request.body(content).timeout(WAITS).send().await).map(drop)
            }
        }
    }

    pub async fn read(&self, path: &str) -> Result<Bytes> {
        match &self.place {
            Place::Folder(root) => match tokio::fs::read(inside(root, path)?).await {
                Ok(content) => Ok(content.into()),
                Err(_) => Err(Error::missing("audio_not_found", "Audio file not found")),
            },
            Place::Bucket { .. } => Ok(self.ask(path, None).await?.bytes().await?),
        }
    }

    async fn ask(&self, path: &str, range: Option<&HeaderValue>) -> Result<reqwest::Response> {
        let Place::Bucket { base, key, bucket } = &self.place else { unreachable!("asked of a folder") };
        let mut request = self.web.get(format!("{base}/storage/v1/object/authenticated/{bucket}/{path}"));
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        failed("storage_download_failed", request.bearer_auth(key).timeout(WAITS).send().await)
    }

    /// Removes files; ones already gone are fine.
    pub async fn remove(&self, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        match &self.place {
            Place::Folder(root) => {
                for path in paths {
                    let gone = tokio::fs::remove_file(inside(root, path)?).await;
                    gone.or_else(
                        |error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) },
                    )?;
                }
                Ok(())
            }
            Place::Bucket { base, key, bucket } => {
                let request = self.web.delete(format!("{base}/storage/v1/object/{bucket}"));
                let request = request.bearer_auth(key).json(&json!({"prefixes": paths}));
                failed("storage_delete_failed", request.timeout(WAITS).send().await).map(drop)
            }
        }
    }

    /// The file as an answer, or the part a player asked for: without a length and parts it can
    /// neither seek nor show how long the audio is. From the bucket it passes through, unkept.
    pub async fn answer(&self, path: &str, kind: &str, kept: &'static str, asked: &HeaderMap) -> Result<Response> {
        let range = asked.get(header::RANGE);
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(kept));
        let kind = HeaderValue::from_str(kind).unwrap_or(HeaderValue::from_static("application/octet-stream"));
        headers.insert(header::CONTENT_TYPE, kind);
        if let Place::Bucket { .. } = &self.place {
            let answer = self.ask(path, range).await?;
            for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE] {
                if let Some(value) = answer.headers().get(&name) {
                    headers.insert(name, value.clone());
                }
            }
            return Ok((answer.status(), headers, Body::from_stream(answer.bytes_stream())).into_response());
        }
        let whole = self.read(path).await?;
        let size = whole.len() as u64;
        Ok(match range.and_then(|range| part(range.to_str().ok()?, size)) {
            None => (headers, whole).into_response(),
            Some(None) => {
                headers.insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{size}"))?);
                (StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response()
            }
            Some(Some((first, last))) => {
                let said = format!("bytes {first}-{last}/{size}");
                headers.insert(header::CONTENT_RANGE, HeaderValue::from_str(&said)?);
                let content = whole.slice(first as usize..=last as usize);
                (StatusCode::PARTIAL_CONTENT, headers, content).into_response()
            }
        })
    }

    /// An address good for an hour, for a player that can't send who asks; `None` from a folder.
    pub async fn address(&self, path: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Signed {
            #[serde(rename = "signedURL")]
            url: String,
        }
        let Place::Bucket { base, key, bucket } = &self.place else { return Ok(None) };
        let request = self.web.post(format!("{base}/storage/v1/object/sign/{bucket}/{path}")).bearer_auth(key);
        let answer = request.json(&json!({"expiresIn": 3600})).timeout(WAITS).send().await;
        let Signed { url } = failed("storage_error", answer)?.json().await?;
        Ok(Some(if url.starts_with('/') { format!("{base}/storage/v1{url}") } else { url }))
    }
}

fn inside(root: &Path, path: &str) -> Result<PathBuf> {
    let plain = Path::new(path).components().all(|part| matches!(part, Component::Normal(_)));
    let wrong = || Error::new(400, "invalid_storage_path", "Invalid storage path");
    if plain { Ok(root.join(path)) } else { Err(wrong()) }
}

/// `bytes=first-last` of a file, both included: `None` for a header to be ignored, `Some(None)`
/// for a part past its end.
pub fn part(range: &str, size: u64) -> Option<Option<(u64, u64)>> {
    let (first, last) = range.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (first, last) = if first.is_empty() {
        (size.saturating_sub(last.parse::<u64>().ok()?), size.saturating_sub(1))
    } else {
        let last = if last.is_empty() { u64::MAX } else { last.parse().ok()? };
        (first.parse().ok()?, last.min(size.saturating_sub(1)))
    };
    Some((first < size && first <= last).then_some((first, last)))
}

impl App {
    pub fn storage(&self) -> Result<Storage> {
        let settings: Arc<Settings> = self.settings();
        Storage::of(self, &settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_a_file() {
        assert_eq!(part("bytes=0-1", 10), Some(Some((0, 1))));
        assert_eq!(part("bytes=4-", 10), Some(Some((4, 9))));
        assert_eq!(part("bytes=-3", 10), Some(Some((7, 9))));
        assert_eq!(part("bytes=0-99", 10), Some(Some((0, 9))));
        assert_eq!(part("bytes=10-", 10), Some(None));
        assert_eq!(part("lines=1-2", 10), None);
    }

    #[test]
    fn a_path_never_leaves_the_folder() {
        assert!(inside(Path::new("/audio"), "speaking/a/b.webm").is_ok());
        for path in ["../secret", "/etc/passwd", "a/../../b"] {
            assert!(inside(Path::new("/audio"), path).is_err(), "{path}");
        }
    }
}
