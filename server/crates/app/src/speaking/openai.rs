//! OpenAI: Whisper hears the answer, and a small model says what numbers can't: its grammar, its
//! sense, its choice of words, and what to tell the learner.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use slovar_core::speech::Timed;
use slovar_core::speech::evidence::Evidence;
use slovar_core::speech::round;
use slovar_kit::{App, Settings};
use std::time::Duration;

const MODEL: &str = "gpt-4o-mini";
/// Whisper tends to drop hesitations, which is exactly what fluency is about; a prompt that has
/// them itself nudges it to keep them.
const FILLERS: &str = "Umm, let me think like, hmm... Okay, here's what I'm, like, thinking.";

pub struct Transcript {
    pub text: String,
    pub words: Vec<Timed>,
    pub confidence: Vec<f64>,
    pub duration_ms: i64,
    /// For the evidence.
    pub raw: Value,
}

/// Why there is no transcript.
#[derive(Debug, PartialEq, Eq)]
pub enum Unheard {
    /// Passes by itself.
    Busy(&'static str),
    /// Our key, or the recording: another try would end the same.
    Refused(&'static str),
    /// An answer in a shape nobody expected.
    Strange,
}

fn unheard(status: u16) -> Unheard {
    match status {
        // 403: the account may not use the model; ours, like a bad key.
        401 | 403 => Unheard::Refused("auth_failed"),
        429 => Unheard::Busy("rate_limited"),
        408 | 409 | 500.. => Unheard::Busy("api_error"),
        // About what was sent: a kind or length Whisper refuses.
        _ => Unheard::Refused("audio_rejected"),
    }
}

pub async fn transcribe(
    app: &App,
    settings: &Settings,
    audio: bytes::Bytes,
    kind: &str,
) -> Result<Transcript, Unheard> {
    #[derive(Deserialize)]
    struct Heard {
        text: String,
        #[serde(default)]
        words: Option<Vec<Word>>,
        duration: Option<f64>,
        language: Option<String>,
    }
    #[derive(Deserialize)]
    struct Word {
        word: String,
        start: f64,
        end: f64,
        probability: Option<f64>,
    }
    // Whisper tells the format by the name's ending.
    let name = format!("recording{}", crate::recording::extension(kind));
    let file = reqwest::multipart::Part::stream(audio).file_name(name).mime_str(kind);
    let form = reqwest::multipart::Form::new()
        .text("model", "whisper-1")
        .text("response_format", "verbose_json")
        .text("timestamp_granularities[]", "word")
        .text("language", "en")
        .text("prompt", FILLERS)
        .part("file", file.map_err(|_| Unheard::Refused("audio_rejected"))?);
    let key = settings.openai_api_key.as_deref().unwrap_or_default();
    let url = format!("{}/audio/transcriptions", settings.openai_url);
    let sent = app.web.post(url).bearer_auth(key).timeout(Duration::from_secs(60)).multipart(form).send().await;
    let answer = sent.map_err(|_| Unheard::Busy("connection_error"))?;
    if answer.status() != 200 {
        return Err(unheard(answer.status().as_u16()));
    }
    let heard: Heard = answer.json().await.map_err(|_| Unheard::Strange)?;
    let ms = |seconds: f64| (seconds * 1000.0).round() as i64;
    let words = heard.words.unwrap_or_default();
    let raw = json!({
        "model": "whisper-1", "language": heard.language, "duration_s": heard.duration, "word_count": words.len(),
    });
    Ok(Transcript {
        text: heard.text.trim().to_owned(),
        confidence: words.iter().map(|word| word.probability.unwrap_or(1.0)).collect(),
        duration_ms: heard.duration.or(words.last().map(|word| word.end)).map_or(0, ms),
        words: words.into_iter().map(|w| Timed { text: w.word, start_ms: ms(w.start), end_ms: ms(w.end) }).collect(),
        raw,
    })
}

/// Why a question to the model has no answer, as the evidence names it.
pub type Unsaid = &'static str;

/// Asks for JSON of the shape `T`.
async fn ask<T: DeserializeOwned>(
    app: &App,
    settings: &Settings,
    system: &str,
    prompt: &str,
    most: u32,
) -> Result<T, Unsaid> {
    #[derive(Deserialize)]
    struct Answer {
        choices: Vec<Choice>,
    }
    #[derive(Deserialize)]
    struct Choice {
        message: Message,
    }
    #[derive(Deserialize)]
    struct Message {
        content: Option<String>,
    }
    let key = settings.openai_api_key.as_deref().unwrap_or_default();
    let body = json!({
        "model": MODEL,
        "max_tokens": most,
        "temperature": 0,
        "response_format": {"type": "json_object"},
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": prompt}],
    });
    let url = format!("{}/chat/completions", settings.openai_url);
    let send = || app.web.post(&url).bearer_auth(key).timeout(Duration::from_secs(30)).json(&body).send();
    let mut answer = send().await;
    if answer.as_ref().map_or(true, |a| a.status().is_server_error() || a.status() == 429) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        answer = send().await;
    }
    let answer = answer.map_err(|_| "api_error")?;
    if answer.status() != 200 {
        return Err("api_error");
    }
    let answer: Answer = answer.json().await.map_err(|_| "api_error")?;
    let said = answer.choices.into_iter().next().and_then(|choice| choice.message.content).unwrap_or_default();
    serde_json::from_str(&said).map_err(|_| "bad_response")
}

fn count(text: &str) -> usize {
    text.split_whitespace().count()
}

pub struct Mistake {
    pub said: String,
    pub better: String,
    pub why: String,
}

pub struct Grammar {
    pub score: f64,
    pub mistakes: Vec<Mistake>,
    pub raw: Value,
}

pub async fn grammar(app: &App, settings: &Settings, transcript: &str) -> Result<Grammar, Unsaid> {
    #[derive(Deserialize)]
    struct Said {
        #[serde(default)]
        errors: Vec<Found>,
        #[serde(default = "perfect")]
        score: f64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Found {
        original: String,
        corrected: String,
        explanation: String,
    }
    fn perfect() -> f64 {
        100.0
    }
    let prompt = format!("Transcript:\n{transcript}");
    let said: Said = ask(app, settings, include_str!("prompts/grammar.txt"), &prompt, 512).await?;
    // A mistake the learner never made is the model's own.
    let heard = transcript.to_lowercase();
    let real = |m: &Found| !m.original.trim().is_empty() && !m.explanation.trim().is_empty();
    let found = said.errors.into_iter().take(8).filter(real);
    let mistakes: Vec<Mistake> = found
        .filter(|m| heard.contains(&m.original.trim().to_lowercase()))
        .map(|m| Mistake { said: m.original, better: m.corrected, why: m.explanation })
        .collect();
    let raw = json!({
        "error_count": mistakes.len(), "word_count": count(transcript), "model": MODEL, "source": "llm",
    });
    Ok(Grammar { score: round(said.score.clamp(0.0, 100.0), 1), mistakes, raw })
}

pub struct Coherence {
    pub score: f64,
    pub why: String,
    pub raw: Value,
}

pub async fn coherence(app: &App, settings: &Settings, question: &str, transcript: &str) -> Result<Coherence, Unsaid> {
    #[derive(Deserialize)]
    struct Said {
        score: f64,
        justification: String,
    }
    let prompt = format!("Question: {question}\n\nStudent answer (verbatim transcript): {transcript}");
    let said: Said = ask(app, settings, include_str!("prompts/coherence.txt"), &prompt, 120).await?;
    let score = said.score.clamp(0.0, 100.0);
    let raw = json!({
        "score": score, "justification": said.justification, "model": MODEL, "word_count": count(transcript),
    });
    Ok(Coherence { score: round(score, 1), why: said.justification, raw })
}

pub async fn vocabulary(app: &App, settings: &Settings, transcript: &str) -> Result<Evidence, Unsaid> {
    let prompt = format!("Transcript:\n{transcript}");
    let said: Value = ask(app, settings, include_str!("prompts/vocabulary.txt"), &prompt, 700).await?;
    Ok(Evidence::read(&said, transcript))
}

/// One thing to tell the learner.
#[derive(Deserialize)]
pub struct Item {
    pub category: String,
    pub severity: String,
    pub original_text: Option<String>,
    pub corrected_text: Option<String>,
    pub explanation: String,
}

impl Item {
    fn is_whole(&self) -> bool {
        matches!(&*self.category, "pronunciation" | "grammar" | "vocabulary" | "coherence" | "fluency")
            && matches!(&*self.severity, "major" | "minor" | "info")
            && !self.explanation.trim().is_empty()
    }
}

pub struct Feedback {
    pub items: Vec<Item>,
    pub raw: Value,
}

/// `evidence`: what the measures found, one line each; the model may name nothing else.
pub async fn feedback(
    app: &App,
    settings: &Settings,
    question: &str,
    transcript: &str,
    evidence: &str,
) -> Result<Feedback, Unsaid> {
    #[derive(Deserialize)]
    struct Said {
        #[serde(default)]
        summary: String,
        #[serde(default)]
        items: Vec<Value>,
    }
    let prompt = format!("Question: {question}\n\nTranscript: {transcript}\n\nEvidence:\n{evidence}");
    let said: Said = ask(app, settings, include_str!("prompts/feedback.txt"), &prompt, 600).await?;
    // One malformed item doesn't cost the learner the others.
    let read = |item: Value| serde_json::from_value::<Item>(item).ok().filter(Item::is_whole);
    let items: Vec<Item> = said.items.into_iter().take(5).filter_map(read).collect();
    let raw = json!({
        "model": MODEL, "summary": said.summary.trim(), "item_count": items.len(), "word_count": count(transcript),
    });
    Ok(Feedback { items, raw })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_whose_fault_it_is() {
        assert_eq!(unheard(401), Unheard::Refused("auth_failed"));
        assert_eq!(unheard(403), Unheard::Refused("auth_failed"));
        assert_eq!(unheard(429), Unheard::Busy("rate_limited"));
        assert_eq!(unheard(503), Unheard::Busy("api_error"));
        assert_eq!(unheard(400), Unheard::Refused("audio_rejected"));
    }
}
