//! Asking DeepSeek (the owner's choice, ADR 0018): an OpenAI-shaped chat. What went wrong is told
//! by a code the web app explains; the log says why, never the text sent or answered.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use slovar_kit::{App, Error, Result, Settings, log};
use std::time::Duration;

/// 20 cards take about 2,500 tokens; the rest is a margin so the JSON is never cut off midway.
const MAX_TOKENS: u32 = 16_000;
/// Up to 50 cards in one draft (ADR 0029).
const WAITS: Duration = Duration::from_secs(180);

/// Why there is no answer. Each feature says it with its own codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NoKey,
    WrongKey,
    NoCredit,
    Busy,
    Unanswered,
}

/// What the model said.
pub struct Said {
    pub text: String,
    /// The longest answer allowed ended it.
    pub cut_off: bool,
}

/// The key, or drafting's «not set up».
pub fn key(settings: &Settings) -> Result<&str> {
    let key = settings.deepseek_api_key.as_deref().filter(|key| !key.is_empty());
    key.ok_or_else(|| drafting(Failure::NoKey))
}

/// Sends one chat request; the answer is ready to be read (or streamed).
pub async fn send(app: &App, settings: &Settings, body: &Value, waits: Duration) -> Result<reqwest::Response, Failure> {
    let key = settings.deepseek_api_key.as_deref().filter(|key| !key.is_empty()).ok_or(Failure::NoKey)?;
    let url = format!("{}/chat/completions", settings.deepseek_url);
    let ask = || app.web.post(&url).bearer_auth(key).timeout(waits).json(body).send();
    let mut answer = ask().await;
    // One more try for what passes by itself.
    if answer.as_ref().map_or(true, |a| a.status().is_server_error() || a.status() == 429) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        answer = ask().await;
    }
    let answer = answer.map_err(|_| Failure::Unanswered)?;
    match answer.status().as_u16() {
        200 => Ok(answer),
        401 => Err(Failure::WrongKey),
        402 => Err(Failure::NoCredit),
        429 => Err(Failure::Busy),
        _ => Err(Failure::Unanswered),
    }
}

/// Asks, and waits for the whole answer.
pub async fn chat(app: &App, settings: &Settings, body: &Value, waits: Duration) -> Result<Said, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        choices: Vec<Choice>,
    }
    #[derive(Deserialize)]
    struct Choice {
        finish_reason: Option<String>,
        message: Message,
    }
    #[derive(Deserialize)]
    struct Message {
        content: Option<String>,
    }
    let answer = send(app, settings, body, waits).await?.json::<Answer>().await.map_err(|_| Failure::Unanswered)?;
    let choice = answer.choices.into_iter().next().ok_or(Failure::Unanswered)?;
    let cut_off = choice.finish_reason.as_deref() == Some("length");
    Ok(Said { text: choice.message.content.unwrap_or_default(), cut_off })
}

pub fn unavailable(message: &'static str) -> Error {
    Error::new(503, "generation_unavailable", message)
}

/// How drafting says it.
fn drafting(failure: Failure) -> Error {
    match failure {
        Failure::NoKey => unavailable("Drafting is not set up on this server"),
        Failure::WrongKey => unavailable("The drafting service key is wrong"),
        Failure::NoCredit => Error::new(503, "generation_no_credits", "The drafting account is out of credit"),
        Failure::Busy => Error::new(503, "generation_busy", "The drafting service is busy"),
        Failure::Unanswered => Error::new(502, "generation_failed", "The drafting service did not answer"),
    }
}

/// Drafting: asks for JSON of the shape `T`.
pub async fn json<T: DeserializeOwned>(app: &App, settings: &Settings, system: &str, prompt: &str) -> Result<T> {
    // Reasoning first made a 20-word draft five times slower and four times longer, with meanings
    // no better (measured 29 October 2026).
    let body = json!({
        "model": settings.deepseek_model,
        "max_tokens": MAX_TOKENS,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": prompt}],
        "response_format": {"type": "json_object"},
        "thinking": {"type": "disabled"},
    });
    // JSON mode may now and then answer with nothing (DeepSeek's docs): one more try.
    for _ in 0..2 {
        let said = chat(app, settings, &body, WAITS).await.map_err(drafting)?;
        if said.cut_off {
            let message = "The draft was cut off; try a shorter text or fewer words";
            return Err(failed("generation_too_long", "length", message));
        }
        if !said.text.trim().is_empty() {
            let shaped = serde_json::from_str(&said.text);
            return shaped.map_err(|_| failed("generation_failed", "shape", "The draft was not in the expected shape"));
        }
    }
    Err(failed("generation_failed", "empty", "The drafting service answered with nothing"))
}

fn failed(code: &'static str, reason: &'static str, message: &'static str) -> Error {
    log::warn("generation failed", &[("code", code.into()), ("reason", reason.into())]);
    Error::new(502, code, message)
}
