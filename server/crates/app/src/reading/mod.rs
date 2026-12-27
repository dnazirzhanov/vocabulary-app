//! Reading Mode: texts people add, their questions and categories; readings given to a group; and
//! the meaning of every word (docs/product/reading-mode-architecture.md).

pub mod answers;
pub mod give;
pub mod gloss;
mod questions;

use crate::decks::drafting;
use crate::me::CardLanguage;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use questions::{Of, QuestionIn, QuestionOut};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use slovar_core::reading::{count_words, minutes, paragraphs};
use slovar_kit::input::{Path, Text, sent};
use slovar_kit::{App, At, Body, Cx, Error, Result, record, together};
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/readings", get(library).post(add))
        .route("/api/readings/{id}", get(show).patch(change).delete(remove))
        .route("/api/readings/{id}/questions", put(set_questions))
        .route("/api/readings/{id}/draft", post(redraft))
        .route("/api/readings/{id}/words", post(gloss::choose_words))
        .route("/api/reading-categories", post(add_category))
        .route("/api/reading-categories/{id}", patch(rename_category).delete(remove_category))
        .route("/api/reading-answers", get(answers::mine).put(answers::give))
        .route("/api/reading-answers/counts", get(answers::counts))
        .route("/api/reading-assignments", get(give::mine).post(give::give))
        .route("/api/reading-assignments/{id}", get(give::show).delete(give::take_back))
        .route("/api/reading-assignments/{id}/answers", get(give::answers))
        .route("/api/prompt-glossary/{kind}/{question_id}", get(gloss::prompt))
}

const MOST_WORDS: usize = 2000;
const MOST_READINGS: i64 = 200;
const MOST_CATEGORIES: i64 = 50;

fn not_found() -> Error {
    Error::missing("reading_not_found", "No such text")
}

fn no_category() -> Error {
    Error::missing("category_not_found", "No such category")
}

/// The library's topics a text of one's own may be filed under.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Topic {
    Science,
    Technology,
    Nature,
    Society,
    Psychology,
    History,
    Culture,
}

impl Topic {
    fn code(self) -> &'static str {
        match self {
            Self::Science => "science",
            Self::Technology => "technology",
            Self::Nature => "nature",
            Self::Society => "society",
            Self::Psychology => "psychology",
            Self::History => "history",
            Self::Culture => "culture",
        }
    }
}

record! {
    /// A text in the library's list.
    #[derive(Serialize)]
    struct Card {
        id: Uuid,
        title: String,
        category_id: Option<Uuid>,
        topic: Option<String>,
        level: Option<String>,
        words: i32,
        /// Its meanings are being written, are ready, or failed.
        status: String,
        created_at: At,
        questions_count: i64,
    }
}

#[derive(Serialize)]
struct CardOut {
    #[serde(flatten)]
    card: Card,
    minutes: i32,
}

impl From<Card> for CardOut {
    fn from(card: Card) -> Self {
        Self { minutes: minutes(card.words, card.level.as_deref()), card }
    }
}

/// The text as the reader opens it.
#[derive(Serialize)]
struct ReadingOut {
    #[serde(flatten)]
    card: CardOut,
    language: String,
    questions: Vec<QuestionOut>,
    body: Box<RawValue>,
    /// Word form → lemma, part of speech (null for a name), meaning, explanation.
    glossary: Box<RawValue>,
}

record! {
    struct Whole { mine: bool, language: String, body: Jsonb<Box<RawValue>>, glossary: Jsonb<Box<RawValue>> }
}

/// A text of mine, or one given to a group of mine (its questions are then the giving's).
/// Someone else's looks like one that doesn't exist.
async fn reading(cx: &Cx, id: Uuid) -> Result<ReadingOut> {
    const SQL: &str = "SELECT r.id, r.title, r.category_id, r.topic, r.level, r.words, r.status, r.created_at,
            0::int8 AS questions_count, r.owner_id = $2 AS mine, r.language, r.body, r.glossary
        FROM readings r WHERE r.id = $1 AND (r.owner_id = $2 OR EXISTS (
            SELECT 1 FROM reading_assignments a JOIN group_members m ON m.group_id = a.group_id
            WHERE a.reading_ref = 'reading:' || r.id AND a.removed_at IS NULL AND m.user_id = $2))";
    let (row, questions) = together!(cx.db.opt(SQL, &[&id, &cx.user.id]), questions::all(&cx.db, Of::Reading(id)))?;
    let row = row.ok_or_else(not_found)?;
    let whole: Whole = slovar_kit::db::Record::read(&row)?;
    let card: Card = slovar_kit::db::Record::read(&row)?;
    Ok(ReadingOut {
        card: card.into(),
        language: whole.language,
        questions: if whole.mine { questions } else { Vec::new() },
        body: whole.body.0,
        glossary: whole.glossary.0,
    })
}

/// Only a text of mine.
async fn own(cx: &Cx, id: Uuid) -> Result<String> {
    const SQL: &str = "SELECT status FROM readings WHERE id = $1 AND owner_id = $2";
    cx.db.opt(SQL, &[&id, &cx.user.id]).await?.ok_or_else(not_found)?.try_get(0).map_err(Error::from)
}

#[derive(Serialize)]
struct Library {
    categories: Vec<Category>,
    readings: Vec<CardOut>,
}

record! {
    #[derive(Serialize)]
    struct Category { id: Uuid, name: String }
}

async fn library(cx: Cx) -> Result<Json<Library>> {
    const READINGS: &str = "SELECT r.id, r.title, r.category_id, r.topic, r.level, r.words, r.status, r.created_at,
            (SELECT count(*) FROM reading_questions q WHERE q.reading_id = r.id) AS questions_count
        FROM readings r WHERE r.owner_id = $1 ORDER BY r.created_at DESC";
    const CATEGORIES: &str = "SELECT id, name FROM reading_categories WHERE owner_id = $1 ORDER BY lower(name)";
    let (categories, readings) =
        together!(cx.db.all(CATEGORIES, &[&cx.user.id]), cx.db.all::<Card>(READINGS, &[&cx.user.id]))?;
    Ok(Json(Library { categories, readings: readings.into_iter().map(CardOut::from).collect() }))
}

type Title = Text<1, 120>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewReading {
    title: Title,
    /// The word limit is checked once it is split into paragraphs.
    text: Text<0, 40_000>,
    /// Under a category of mine, or one of the library's topics, or neither: never both.
    category_id: Option<Uuid>,
    topic: Option<Topic>,
}

/// Saved at once; its meanings are written after the answer, and the reader shows them when ready.
async fn add(cx: Cx, headers: HeaderMap, Body(body): Body<NewReading>) -> Result<(StatusCode, Json<ReadingOut>)> {
    let provider = drafting::provider(&cx, &headers)?;
    if body.category_id.is_some() && body.topic.is_some() {
        return Err(Error::invalid("invalid_request", "Invalid request"));
    }
    let parts = paragraphs(&body.text);
    let words = count_words(&parts);
    if words == 0 {
        return Err(Error::invalid("reading_empty", "The text has no English words"));
    }
    if words > MOST_WORDS {
        return Err(Error::invalid("reading_too_long", format!("A text is at most {MOST_WORDS} words")));
    }
    const SQL: &str = "INSERT INTO readings (id, owner_id, category_id, topic, title, body, words, language, glossary,
            status, created_at, updated_at)
        SELECT $1::uuid, $2::uuid, $3::uuid, $4::text, $5::text, $6::jsonb, $7::int4, $8::text, '{}', 'drafting',
            $9::timestamptz, $9
        WHERE (SELECT count(*) FROM readings WHERE owner_id = $2) < $10::int8";
    let id = Uuid::new_v4();
    let language = CardLanguage::of(cx.user.language.as_deref());
    let topic = body.topic.map(Topic::code);
    let params: [slovar_kit::db::Param<'_>; 10] = [
        &id,
        &cx.user.id,
        &body.category_id,
        &topic,
        &&*body.title,
        &Jsonb(&parts),
        &(words as i32),
        &language.code(),
        &At(cx.now),
        &MOST_READINGS,
    ];
    if let Some(category) = body.category_id {
        own_category(&cx, category).await?;
    }
    if cx.db.run(SQL, &params).await? == 0 {
        return Err(Error::conflict("too_many_readings", format!("At most {MOST_READINGS} texts")));
    }
    let saved = reading(&cx, id).await?;
    let drafting = gloss::Drafting { app: cx.app.clone(), settings: cx.settings.clone(), provider, now: cx.now };
    // Its connection goes back before the meanings are asked for.
    let app = cx.app.clone();
    drop(cx);
    app.later(drafting.write(id)).await;
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn show(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<ReadingOut>> {
    reading(&cx, id).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    title: Option<Title>,
    /// `null` takes it out of its category.
    #[serde(default, deserialize_with = "sent")]
    category_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "sent")]
    topic: Option<Option<Topic>>,
}

/// Only the fields sent change. A text is under a category or a topic, never both.
async fn change(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<Changes>) -> Result<Json<ReadingOut>> {
    own(&cx, id).await?;
    if let Some(Some(category)) = body.category_id {
        own_category(&cx, category).await?;
    }
    const SQL: &str = "UPDATE readings SET title = coalesce($2, title), updated_at = $7,
            category_id = CASE WHEN $5 AND $6::text IS NOT NULL THEN NULL WHEN $3 THEN $4::uuid ELSE category_id END,
            topic = CASE WHEN $5 THEN $6 WHEN $3 AND $4 IS NOT NULL THEN NULL ELSE topic END
        WHERE id = $1";
    let title = body.title.as_deref();
    let (category, topic) = (body.category_id.flatten(), body.topic.flatten().map(Topic::code));
    let moves = (body.category_id.is_some(), body.topic.is_some());
    cx.db.run(SQL, &[&id, &title, &moves.0, &category, &moves.1, &topic, &At(cx.now)]).await?;
    reading(&cx, id).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Questions {
    questions: Vec<QuestionIn>,
}

/// My text's questions, changed, added to or dropped: the draft is only a start.
async fn set_questions(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<Questions>) -> Result<Json<ReadingOut>> {
    questions::few(&body.questions)?;
    own(&cx, id).await?;
    cx.db.begin();
    questions::replace(&cx.db, Of::Reading(id), &body.questions).await?;
    cx.db.run("UPDATE readings SET updated_at = $2 WHERE id = $1", &[&id, &At(cx.now)]).await?;
    cx.db.commit().await?;
    reading(&cx, id).await.map(Json)
}

async fn remove(cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    let gone = cx.db.run("DELETE FROM readings WHERE id = $1 AND owner_id = $2", &[&id, &cx.user.id]).await?;
    if gone == 0 { Err(not_found()) } else { Ok(StatusCode::NO_CONTENT) }
}

/// Its meanings again, after they failed.
async fn redraft(cx: Cx, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<ReadingOut>> {
    let provider = drafting::provider(&cx, &headers)?;
    if own(&cx, id).await? != "failed" {
        return Err(Error::conflict("reading_not_failed", "Its meanings are not failed"));
    }
    const SQL: &str = "UPDATE readings SET status = 'drafting', updated_at = $2 WHERE id = $1";
    cx.db.run(SQL, &[&id, &At(cx.now)]).await?;
    let mut saved = reading(&cx, id).await?;
    saved.questions.clear();
    let drafting = gloss::Drafting { app: cx.app.clone(), settings: cx.settings.clone(), provider, now: cx.now };
    let app = cx.app.clone();
    drop(cx);
    app.later(drafting.write(id)).await;
    Ok(Json(saved))
}

// --- categories ---

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryIn {
    name: Text<1, 40>,
}

fn same_name(error: Error) -> Error {
    if error.is_duplicate() { Error::conflict("category_exists", "A category with this name exists") } else { error }
}

async fn own_category(cx: &Cx, id: Uuid) -> Result<()> {
    const SQL: &str = "SELECT 1 FROM reading_categories WHERE id = $1 AND owner_id = $2";
    cx.db.opt(SQL, &[&id, &cx.user.id]).await?.map(drop).ok_or_else(no_category)
}

async fn add_category(cx: Cx, Body(body): Body<CategoryIn>) -> Result<(StatusCode, Json<Category>)> {
    const SQL: &str = "INSERT INTO reading_categories (id, owner_id, name, created_at)
        SELECT $1::uuid, $2::uuid, $3::text, $4::timestamptz
        WHERE (SELECT count(*) FROM reading_categories WHERE owner_id = $2) < $5::int8";
    let category = Category { id: Uuid::new_v4(), name: body.name.into_inner() };
    let params: [slovar_kit::db::Param<'_>; 5] =
        [&category.id, &cx.user.id, &category.name, &At(cx.now), &MOST_CATEGORIES];
    if cx.db.run(SQL, &params).await.map_err(same_name)? == 0 {
        return Err(Error::conflict("too_many_categories", format!("At most {MOST_CATEGORIES} categories")));
    }
    Ok((StatusCode::CREATED, Json(category)))
}

async fn rename_category(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<CategoryIn>) -> Result<Json<Category>> {
    const SQL: &str = "UPDATE reading_categories SET name = $3 WHERE id = $1 AND owner_id = $2";
    let name = body.name.into_inner();
    let renamed = cx.db.run(SQL, &[&id, &cx.user.id, &name]).await.map_err(same_name)?;
    if renamed == 0 { Err(no_category()) } else { Ok(Json(Category { id, name })) }
}

/// Its texts stay, outside any category.
async fn remove_category(cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    const SQL: &str = "DELETE FROM reading_categories WHERE id = $1 AND owner_id = $2";
    if cx.db.run(SQL, &[&id, &cx.user.id]).await? == 0 { Err(no_category()) } else { Ok(StatusCode::NO_CONTENT) }
}
