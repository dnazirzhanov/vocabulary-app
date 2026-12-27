//! A learner says a card is wrong. Content editors read every report; a deck's author, those on
//! their own cards. A report stays open until the card is corrected or it is marked done.

use crate::study::shelf::{deck_not_found, visible};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use slovar_core::names::squash;
use slovar_kit::input::{Path, Text};
use slovar_kit::settings::listed;
use slovar_kit::{App, At, Body, Cx, Error, Result, record, together};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/card-reports", post(report).get(all))
        .route("/api/card-reports/{word_id}/resolve", post(resolve))
        .route("/api/decks/{deck_id}/card-reports", get(of_deck))
}

/// More in a day is not someone reading cards carefully.
const MOST_A_DAY: i64 = 30;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Translation,
    Example,
    Other,
}

impl Reason {
    fn name(self) -> &'static str {
        match self {
            Self::Translation => "translation",
            Self::Example => "example",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub deck_id: Text<1, 64>,
    pub word_id: Text<1, 64>,
    pub reason: Reason,
    #[serde(default)]
    pub note: Option<Text<0, 300>>,
}

pub fn word_not_found() -> Error {
    Error::missing("word_not_found", "Word not found")
}

/// Reported again, the open report takes the new reason and note.
pub async fn keep(cx: &Cx, report: &Report, at: Timestamp) -> Result<()> {
    const IN_DECK: &str = "SELECT EXISTS (SELECT 1 FROM deck_words WHERE deck_id = $1 AND word_id = $2)";
    const AGAIN: &str = "UPDATE card_reports SET reason = $3, note = coalesce($4, note)
        WHERE user_id = $1 AND word_id = $2 AND resolved_at IS NULL";
    const NEW: &str = "INSERT INTO card_reports (id, user_id, word_id, reason, note, created_at)
        SELECT $1::uuid, $2::uuid, $3::text, $4::text, $5::text, $6::timestamptz
        WHERE (SELECT count(*) FROM card_reports WHERE user_id = $2 AND created_at > $6::timestamptz - interval '1 day') < $7";
    let (_, in_deck) = together!(
        visible(&cx.db, &cx.settings, &cx.user, &report.deck_id),
        cx.db.value::<bool>(IN_DECK, &[&&*report.deck_id, &&*report.word_id]),
    )?;
    if !in_deck {
        return Err(word_not_found());
    }
    let note = report.note.as_deref().map(squash).filter(|note| !note.is_empty());
    let (word, reason, at) = (&*report.word_id, report.reason.name(), At(at));
    if cx.db.run(AGAIN, &[&cx.user.id, &word, &reason, &note]).await? > 0 {
        return Ok(());
    }
    match cx.db.run(NEW, &[&Uuid::new_v4(), &cx.user.id, &word, &reason, &note, &at, &MOST_A_DAY]).await? {
        0 => Err(Error::new(429, "too_many_reports", "Too many reports today")),
        _ => Ok(()),
    }
}

async fn report(cx: Cx, Body(body): Body<Report>) -> Result<StatusCode> {
    keep(&cx, &body, cx.now).await?;
    Ok(StatusCode::NO_CONTENT)
}

record! {
    #[derive(Serialize)]
    struct Reported {
        word_id: String,
        headword: String,
        translation: String,
        example: String,
        translation_wrong: i64,
        example_wrong: i64,
        other: i64,
        /// What learners wrote, the latest five first.
        notes: Vec<String>,
        last_at: At,
    }
}

#[derive(Serialize)]
struct Reports {
    cards: Vec<Reported>,
}

async fn open(cx: &Cx, deck_id: Option<&str>) -> Result<Json<Reports>> {
    const SQL: &str = "SELECT w.id AS word_id, w.headword, w.translation, w.example,
            count(*) FILTER (WHERE r.reason = 'translation') AS translation_wrong,
            count(*) FILTER (WHERE r.reason = 'example') AS example_wrong,
            count(*) FILTER (WHERE r.reason = 'other') AS other,
            coalesce((array_agg(r.note ORDER BY r.created_at DESC) FILTER (WHERE r.note <> ''))[1:5], '{}') AS notes,
            max(r.created_at) AS last_at
        FROM card_reports r JOIN words w ON w.id = r.word_id
        WHERE r.resolved_at IS NULL AND ($1::text IS NULL OR w.owner_deck_id = $1)
        GROUP BY w.id ORDER BY last_at DESC";
    Ok(Json(Reports { cards: cx.db.all(SQL, &[&deck_id]).await? }))
}

fn is_editor(cx: &Cx) -> bool {
    listed(&cx.settings.content_editors, &cx.user.auth_subject)
}

/// On any card: they are how the cards, and the AI that drafts them, get better.
async fn all(cx: Cx) -> Result<Json<Reports>> {
    if !is_editor(&cx) {
        return Err(Error::new(403, "not_allowed", "Only the content editors read these"));
    }
    open(&cx, None).await
}

async fn of_deck(cx: Cx, Path(deck_id): Path<Text<0, 64>>) -> Result<Json<Reports>> {
    const MINE: &str = "SELECT EXISTS (SELECT 1 FROM decks WHERE id = $1 AND owner_id = $2)";
    if !cx.db.value::<bool>(MINE, &[&&*deck_id, &cx.user.id]).await? {
        return Err(deck_not_found());
    }
    open(&cx, Some(&deck_id)).await
}

/// Done, says whoever reads the card's reports.
async fn resolve(cx: Cx, Path(word_id): Path<Text<0, 64>>) -> Result<StatusCode> {
    const MAY: &str = "SELECT EXISTS (SELECT 1 FROM words w LEFT JOIN decks d ON d.id = w.owner_deck_id
        WHERE w.id = $1 AND ($3 OR d.owner_id = $2))";
    if !cx.db.value::<bool>(MAY, &[&&*word_id, &cx.user.id, &is_editor(&cx)]).await? {
        return Err(word_not_found());
    }
    const DONE: &str = "UPDATE card_reports SET resolved_at = $2 WHERE word_id = $1 AND resolved_at IS NULL";
    cx.db.run(DONE, &[&&*word_id, &At(cx.now)]).await?;
    Ok(StatusCode::NO_CONTENT)
}
