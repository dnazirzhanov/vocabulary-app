//! A recording as a browser sends it, for Speaking and Shadowing.

use axum::extract::Multipart;
use bytes::Bytes;
use slovar_kit::{Error, Result};

/// The file's extension, by what the browser recorded: Safari records MP4, not WebM.
pub fn extension(kind: &str) -> &'static str {
    match kind.split(';').next().unwrap_or("").trim().to_lowercase().as_str() {
        "audio/mp4" => ".m4a",
        "audio/ogg" => ".ogg",
        "audio/mpeg" => ".mp3",
        "audio/wav" | "audio/x-wav" => ".wav",
        _ => ".webm",
    }
}

/// The file, its kind and how long it is.
pub struct Recording {
    pub content: Bytes,
    pub kind: String,
    pub duration_ms: Option<i32>,
    pub sample_rate: Option<i32>,
}

impl Recording {
    pub async fn read(mut form: Multipart, most: usize) -> Result<Self> {
        let refused = |_| Error::invalid("invalid_request", "Invalid request");
        let too_large = || Error::new(413, "audio_too_large", "Recording exceeds maximum allowed size");
        let (mut file, mut duration_ms, mut sample_rate) = (None, None, None);
        while let Some(field) = form.next_field().await.map_err(refused)? {
            match field.name() {
                Some("file") => {
                    let kind = field.content_type().unwrap_or("audio/webm").to_owned();
                    // Past the route's own limit the body simply ends in an error.
                    let content = field.bytes().await.map_err(|_| too_large())?;
                    if content.len() > most {
                        return Err(too_large());
                    }
                    file = Some((content, kind));
                }
                Some(name @ ("duration_ms" | "sample_rate")) => {
                    let wrong = Error::invalid("invalid_request", format!("Invalid fields: {name}"));
                    let place = if name == "duration_ms" { &mut duration_ms } else { &mut sample_rate };
                    let said = field.text().await.map_err(refused)?;
                    *place = (!said.is_empty()).then(|| said.parse().map_err(|_| wrong)).transpose()?;
                }
                _ => {}
            }
        }
        let (content, kind) = file.ok_or_else(|| Error::invalid("invalid_request", "Invalid fields: file"))?;
        Ok(Self { content, kind, duration_ms, sample_rate })
    }
}
