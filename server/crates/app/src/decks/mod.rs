//! Decks people write (ADR 0017, 0019): whoever makes one owns it, learns it, and may give it to a
//! group they own. The screens that list decks for studying are in `study::progress`.

pub mod draft;
pub mod drafting;
pub mod give;
pub mod write;

use crate::study::progress::AssignedGroup;
use crate::study::shelf::deck_not_found;
use crate::study::words::{Word, word_columns};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use slovar_core::cards::flags;
use slovar_kit::db::Record;
use slovar_kit::input::{Path, Text};
use slovar_kit::{App, At, Cx, Db, Result, record, together};
use std::collections::HashMap;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/decks/mine", get(mine))
        .route("/api/decks", post(write::create))
        .route("/api/decks/{deck_id}", patch(write::rename).delete(write::remove))
        .route("/api/decks/{deck_id}/edit", get(edit))
        .route("/api/decks/{deck_id}/words", post(write::add_word))
        .route("/api/decks/{deck_id}/words/{word_id}", put(write::edit_word).delete(write::remove_word))
        .route("/api/decks/{deck_id}/generate", post(drafting::from_text))
        .route("/api/decks/{deck_id}/words/fill", post(drafting::from_words))
        .route("/api/decks/{deck_id}/words/topic", post(drafting::from_topic))
        .route("/api/decks/{deck_id}/words/suggest", post(drafting::suggest))
        .route("/api/decks/{deck_id}/publish", post(give::publish))
        .route("/api/groups/{group_id}/decks/{deck_id}", patch(give::set_due).delete(give::take_back))
}

/// Room to grow a topic deck day by day (ADR 0019).
pub const MOST_WORDS: usize = 500;
const MOST_DECKS: i64 = 100;
/// Photos read into a deck's drafts (ADR 0029).
const MOST_PHOTOS: i16 = 8;

/// A deck's or word's id, as a path names it.
pub type Id = Text<1, 64>;

record! {
    /// A deck of the learner's own.
    pub struct Own {
        pub id: String,
        pub title: String,
        /// What its next card's translations are written in: the last chosen (ADR 0055).
        pub explanation_language: String,
        pub photos_used: i16,
    }
}

/// Someone else's deck is indistinguishable from a missing one.
pub async fn own(db: &Db, owner: Uuid, deck_id: &str) -> Result<Own> {
    find_own(db, owner, deck_id).await?.ok_or_else(deck_not_found)
}

pub async fn find_own(db: &Db, owner: Uuid, deck_id: &str) -> Result<Option<Own>> {
    const SQL: &str = "SELECT id, title, explanation_language, photos_used FROM decks
        WHERE id = $1 AND kind = 'user' AND owner_id = $2";
    db.first(SQL, &[&deck_id, &owner]).await
}

#[derive(Serialize)]
pub struct DeckOut {
    id: String,
    title: String,
    status: &'static str,
    created_at: At,
    words: Vec<WordOut>,
    /// Those it is given to now.
    groups: Vec<AssignedGroup>,
    /// What it has been grown with, the latest first.
    topics: Vec<String>,
    language: String,
    photos_left: i16,
}

#[derive(Serialize)]
struct WordOut {
    word: Word,
    /// Linked, not copied, so nobody meets it twice; the course's, so not edited here.
    from_course: bool,
    source_sentence: Option<String>,
    flags: Vec<&'static str>,
}

/// Decks as their giver sees them, in the order asked. A course level is given by many people:
/// `viewer` sees only the groups they are in.
pub async fn shown(db: &Db, ids: &[String], viewer: Option<Uuid>) -> Result<Vec<DeckOut>> {
    const WORDS: &str = concat!(
        "SELECT x.deck_id, w.owner_deck_id IS DISTINCT FROM x.deck_id AS from_course, w.source_sentence, ",
        word_columns!(),
        " FROM deck_words x JOIN words w ON w.id = x.word_id WHERE x.deck_id = ANY($1) ORDER BY x.position"
    );
    const GROUPS: &str = "SELECT a.deck_id, g.id, g.name, a.due_on
        FROM deck_assignments a JOIN groups g ON g.id = a.group_id
        WHERE a.deck_id = ANY($1) AND a.removed_at IS NULL AND ($2::uuid IS NULL OR EXISTS (
            SELECT 1 FROM group_members m WHERE m.group_id = g.id AND m.user_id = $2))
        ORDER BY a.assigned_at";
    let (decks, words, groups, topics) = together!(
        db.rows(
            "SELECT id, title, status, created_at, explanation_language, photos_used FROM decks WHERE id = ANY($1)",
            &[&ids]
        ),
        db.rows(WORDS, &[&ids]),
        db.rows(GROUPS, &[&ids, &viewer]),
        db.rows("SELECT deck_id, topic FROM deck_topics WHERE deck_id = ANY($1) ORDER BY used_at DESC, key", &[&ids]),
    )?;
    let mut found: HashMap<String, DeckOut> = HashMap::new();
    for row in &decks {
        let (id, status): (String, &str) = (row.try_get("id")?, row.try_get("status")?);
        let deck = DeckOut {
            id: id.clone(),
            title: row.try_get("title")?,
            status: if status == "published" { "published" } else { "draft" },
            created_at: row.try_get("created_at")?,
            words: Vec::new(),
            groups: Vec::new(),
            topics: Vec::new(),
            language: row.try_get("explanation_language")?,
            photos_left: (MOST_PHOTOS - row.try_get::<_, i16>("photos_used")?).max(0),
        };
        found.insert(id, deck);
    }
    for row in &words {
        let Some(deck) = found.get_mut(row.try_get::<_, &str>("deck_id")?) else { continue };
        let (word, from_course) = (Word::read(row)?, row.try_get("from_course")?);
        let check =
            || flags(&word.headword, &word.translation, &word.example, &word.language, &word.example_translation);
        let flags = if from_course { Vec::new() } else { check() };
        deck.words.push(WordOut { flags, word, from_course, source_sentence: row.try_get("source_sentence")? });
    }
    for row in &groups {
        if let Some(deck) = found.get_mut(row.try_get::<_, &str>(0)?) {
            deck.groups.push(AssignedGroup { id: row.try_get(1)?, name: row.try_get(2)?, due_on: row.try_get(3)? });
        }
    }
    for row in &topics {
        if let Some(deck) = found.get_mut(row.try_get::<_, &str>(0)?) {
            deck.topics.push(row.try_get(1)?);
        }
    }
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

async fn shown_one(db: &Db, id: &str, viewer: Option<Uuid>) -> Result<DeckOut> {
    shown(db, &[id.to_owned()], viewer).await?.pop().ok_or_else(deck_not_found)
}

/// Keeps the change and shows the deck, in one trip.
async fn kept(cx: &Cx, id: &str) -> Result<Json<DeckOut>> {
    let (_, deck) = together!(cx.db.commit(), shown_one(&cx.db, id, None))?;
    Ok(Json(deck))
}

/// My decks, the newest first.
async fn mine(cx: Cx) -> Result<Json<Vec<DeckOut>>> {
    const SQL: &str = "SELECT id FROM decks WHERE kind = 'user' AND owner_id = $1 ORDER BY created_at DESC, id";
    let ids = cx.db.column::<String>(SQL, &[&cx.user.id]).await?;
    Ok(Json(shown(&cx.db, &ids, None).await?))
}

/// A deck as the one who gives it edits it: their own, or a level of the course.
async fn edit(cx: Cx, Path(deck_id): Path<Id>) -> Result<Json<DeckOut>> {
    let (_, deck) = together!(
        give::givable(&cx.db, &cx.settings, &cx.user, &deck_id),
        shown_one(&cx.db, &deck_id, Some(cx.user.id))
    )?;
    Ok(Json(deck))
}

/// The reading a deck was made from: a library article, `library:<its id>`, or a text someone
/// added, `reading:<its id>`.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct ReadingRef(pub String);

impl TryFrom<String> for ReadingRef {
    type Error = &'static str;
    fn try_from(text: String) -> std::result::Result<Self, &'static str> {
        let slug = |id: &str| {
            (1..=60).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        let known = match text.split_once(':') {
            Some(("library", id)) => slug(id),
            Some(("reading", id)) => is_uuid(id),
            _ => false,
        };
        if known { Ok(Self(text)) } else { Err("not a reading") }
    }
}

/// A UUID as it is always written here: lowercase, with hyphens.
pub fn is_uuid(text: &str) -> bool {
    Uuid::try_parse(text).is_ok_and(|id| id.to_string() == text)
}
