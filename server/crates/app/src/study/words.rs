//! The words of a deck, and the glossary behind a tapped word.

use super::shelf::visible;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use sha2::{Digest, Sha256};
use slovar_core::fsrs::{self, Card};
use slovar_kit::db::{Record, Row};
use slovar_kit::input::Path;
use slovar_kit::{App, At, Cx, Result, record, together};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::{Arc, Mutex, PoisonError};

pub fn routes() -> Router<App> {
    Router::new().route("/api/decks/{deck_id}/words", get(of_deck)).route("/api/glossary", get(glossary))
}

record! {
    /// A card, as every screen shows it.
    #[derive(Clone, Serialize)]
    pub struct Word {
        pub id: String,
        pub headword: String,
        pub pos: String,
        pub translation: String,
        pub example: String,
        pub example_translation: String,
        /// What the translations are written in; the glossary is for Russian ones only.
        pub language: String,
        pub illustration: Option<String>,
    }
}

/// [`Word`]'s columns, of `words w`.
macro_rules! word_columns {
    () => {
        "w.id, w.headword, w.pos, w.translation, w.example, w.example_translation, w.language, w.illustration"
    };
}
pub(crate) use word_columns;

/// A word's schedule from `user_word_progress` columns, `None` when it was never met.
pub fn card_of(row: &Row) -> Result<Option<Card>> {
    let Some(state) = row.try_get::<_, Option<i16>>("fsrs_state")? else { return Ok(None) };
    Ok(Some(Card {
        state,
        step: row.try_get("fsrs_step")?,
        stability: row.try_get("stability")?,
        difficulty: row.try_get("difficulty")?,
        due_at: row.try_get("due_at")?,
        last_reviewed_at: row.try_get("last_reviewed_at")?,
    }))
}

/// The columns [`card_of`] reads, of `user_word_progress p`.
macro_rules! card_columns {
    () => {
        "p.fsrs_state, p.fsrs_step, p.stability, p.difficulty, p.due_at, p.last_reviewed_at"
    };
}
pub(crate) use card_columns;

#[derive(Serialize)]
struct DeckWord {
    /// Counted as they stand: stored positions are only an order.
    position: usize,
    word: Word,
    status: &'static str,
    next_review_at: Option<At>,
}

async fn of_deck(cx: Cx, Path(deck_id): Path<String>) -> Result<Json<Vec<DeckWord>>> {
    const SQL: &str = concat!(
        "SELECT ",
        word_columns!(),
        ", ",
        card_columns!(),
        ", p.lapses
        FROM deck_words d JOIN words w ON w.id = d.word_id
        LEFT JOIN user_word_progress p ON p.word_id = w.id AND p.user_id = $1
        WHERE d.deck_id = $2 ORDER BY d.position"
    );
    let (_, rows) =
        together!(visible(&cx.db, &cx.settings, &cx.user, &deck_id), cx.db.rows(SQL, &[&cx.user.id, &deck_id]),)?;
    let words = rows.iter().enumerate().map(|(position, row)| {
        let card = card_of(row)?;
        let lapses: Option<i32> = row.try_get("lapses")?;
        let status = match card {
            None => "not_started",
            Some(card) if fsrs::is_well_learned(card.state, card.stability) => "well_learned",
            Some(card) if card.state == fsrs::LEARNING && lapses == Some(0) => "new",
            Some(_) => "learning",
        };
        Ok(DeckWord { position, word: Word::read(row)?, status, next_review_at: card.map(|card| At(card.due_at)) })
    });
    words.collect::<Result<_>>().map(Json)
}

record! {
    #[derive(Serialize)]
    struct Entry { #[serde(skip)] form: String, ru: String, lemma: Option<String>, note: Option<String> }
}

/// The glossary as sent, with a tag of its content. It changes only when content is loaded, before
/// the server starts, so it is built once.
#[derive(Clone)]
struct GlossaryFile {
    body: axum::body::Bytes,
    tag: HeaderValue,
}

static GLOSSARY: Mutex<Option<Arc<GlossaryFile>>> = Mutex::new(None);

pub fn forget_glossary() {
    *GLOSSARY.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// A tag of what is sent: a browser that has it is told «not modified».
pub fn tag_of(body: &[u8]) -> Result<HeaderValue> {
    let mut tag = String::from('"');
    for byte in &Sha256::digest(body)[..10] {
        let _ = write!(tag, "{byte:02x}");
    }
    tag.push('"');
    HeaderValue::from_str(&tag).map_err(slovar_kit::Error::internal)
}

pub fn tagged(asked: &HeaderMap, body: axum::body::Bytes, tag: HeaderValue) -> Response {
    let same = asked.get(header::IF_NONE_MATCH) == Some(&tag);
    let headers = [(header::ETAG, tag), (header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"))];
    if same {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    (headers, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn glossary(State(_): State<App>, headers: HeaderMap, cx: Cx) -> Result<Response> {
    let kept = GLOSSARY.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let file = match kept {
        Some(file) => file,
        None => {
            let entries = cx.db.all::<Entry>("SELECT form, ru, lemma, note FROM glossary", &[]).await?;
            let by_form: BTreeMap<&str, &Entry> = entries.iter().map(|entry| (entry.form.as_str(), entry)).collect();
            let body = axum::body::Bytes::from(serde_json::to_vec(&by_form)?);
            let file = Arc::new(GlossaryFile { tag: tag_of(&body)?, body });
            *GLOSSARY.lock().unwrap_or_else(PoisonError::into_inner) = Some(file.clone());
            file
        }
    };
    Ok(tagged(&headers, file.body.clone(), file.tag.clone()))
}
