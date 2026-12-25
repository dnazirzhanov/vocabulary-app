//! One voice for every word (ADR 0070): a card's word or example the app has no recording of is
//! spoken once by Azure's neural voice, kept, and served to everyone from then on, so a whole class
//! hears the same thing. A known text costs nothing; new ones are limited a day.

use axum::Router;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use bytes::Bytes;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use slovar_kit::input::{Query, Text};
use slovar_kit::limits::{DAY, Limit};
use slovar_kit::{App, Cx, Error, Result, Settings};
use std::fmt::Write;
use std::time::Duration;

pub fn routes() -> Router<App> {
    Router::new().route("/api/pronunciation", get(speak))
}

const VOICE: &str = "en-US-AvaNeural";
const NEW_WORDS: Limit = Limit {
    name: "pronunciations",
    window: DAY,
    code: "pronunciation_limit",
    message: "Too many new words spoken today; try again tomorrow",
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Word,
    Example,
}

impl Kind {
    fn code(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Example => "example",
        }
    }

    fn longest(self) -> usize {
        match self {
            Self::Word => 64,
            Self::Example => 300,
        }
    }
}

#[derive(Deserialize)]
struct Asked {
    kind: Kind,
    text: Text<1, 400>,
}

/// The text as it is spoken and kept; refused unless it is a card's English.
fn spoken(kind: Kind, text: &str) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let ordinary = |c: char| c.is_ascii_alphanumeric() || " '’-.,!?;:()\"“”".contains(c);
    let english = text.chars().all(ordinary) && text.chars().any(|c| c.is_ascii_alphabetic());
    if !english || text.chars().count() > kind.longest() {
        return Err(Error::invalid("bad_text", "Only a card's English word or example can be spoken"));
    }
    Ok(text)
}

async fn speak(mut cx: Cx, Query(asked): Query<Asked>) -> Result<Response> {
    let (kind, text) = (asked.kind.code(), spoken(asked.kind, &asked.text)?);
    let digest = Sha256::digest(format!("{VOICE}|{kind}|{text}"));
    let key = digest.iter().fold(String::with_capacity(64), |mut key, byte| {
        let _ = write!(key, "{byte:02x}");
        key
    });
    let storage = cx.app.storage()?;
    let known = cx.db.opt("SELECT storage_path FROM pronunciation_audio WHERE key = $1", &[&key]).await?;
    let audio = if let Some(known) = known {
        let path: String = known.try_get(0)?;
        drop(cx);
        storage.read(&path).await?
    } else {
        cx.count(&NEW_WORDS, cx.settings.pronunciations_per_day)?;
        let path = format!("pronunciation/{key}.mp3");
        let (app, settings) = (cx.app.clone(), cx.settings.clone());
        let made = async {
            let audio = synthesize(&app, &settings, &text).await?;
            storage.put(&path, audio.clone(), "audio/mpeg").await?;
            Ok(audio)
        };
        let audio = cx.outside(made).await?;
        // Two learners asked at once: the same file, kept once.
        const KEEP: &str = "INSERT INTO pronunciation_audio (key, voice, kind, text, storage_path, byte_size)
            VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (key) DO NOTHING";
        cx.db.run(KEEP, &[&key, &VOICE, &kind, &text, &path, &(audio.len() as i32)]).await?;
        audio
    };
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg")),
        // The same text is the same file for everyone, for good.
        (header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable")),
    ];
    Ok((headers, audio).into_response())
}

async fn synthesize(app: &App, settings: &Settings, text: &str) -> Result<Bytes> {
    let not_set_up = || Error::new(503, "tts_unavailable", "The voice is not set up");
    let failed = || Error::new(502, "tts_failed", "The voice could not be reached");
    let key = settings.azure_speech_key.as_deref().filter(|key| !key.is_empty()).ok_or_else(not_set_up)?;
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let ssml = format!("<speak version='1.0' xml:lang='en-US'><voice name='{VOICE}'>{text}</voice></speak>");
    let answer = app
        .web
        .post(settings.azure_tts_url())
        .header("ocp-apim-subscription-key", key)
        .header("content-type", "application/ssml+xml")
        .header("x-microsoft-outputformat", "audio-24khz-48kbitrate-mono-mp3")
        .header("user-agent", "slovar")
        .timeout(Duration::from_secs(20))
        .body(ssml)
        .send()
        .await
        .map_err(|_| failed())?;
    if !answer.status().is_success() {
        return Err(Error::new(502, "tts_failed", format!("The voice failed ({})", answer.status().as_u16())));
    }
    let audio = answer.bytes().await.map_err(|_| failed())?;
    if audio.is_empty() { Err(failed()) } else { Ok(audio) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cards_english_is_spoken() {
        assert_eq!(spoken(Kind::Word, "  well-known ").expect("spoken"), "well-known");
        for text in ["<speak>hi</speak>", "привет", "123", "  "] {
            assert!(spoken(Kind::Word, text).is_err(), "{text}");
        }
        assert!(spoken(Kind::Word, &"x".repeat(65)).is_err());
        assert!(spoken(Kind::Example, &"x".repeat(65)).is_ok());
    }
}
