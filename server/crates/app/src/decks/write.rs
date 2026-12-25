//! Writing a deck: from the app's screens, and from a device that changed it offline (`sync`),
//! through the same functions. The caller begins, commits, and has locked the owner.
//!
//! A word the course already has (same spelling and part of speech) is linked, not copied, so
//! nobody learns it twice. Corrections are allowed after publishing: learners see the corrected
//! word at its next showing, and their schedule is untouched.

use super::draft::Pos;
use super::{DeckOut, Id, MOST_DECKS, MOST_WORDS, Own, kept, own};
use crate::me::CardLanguage;
use axum::Json;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use slovar_core::cards::{valid_headword, word_key};
use slovar_kit::auth::User;
use slovar_kit::input::{Path, Text};
use slovar_kit::{At, Body, Cx, Db, Error, Result, record};
use uuid::Uuid;

/// The course is written in Russian, so only a Russian card can be one of its words.
const COURSE_LANGUAGE: &str = "ru";

fn new_id(prefix: &str) -> String {
    format!("{prefix}-{:012x}", rand::random::<u64>() >> 16)
}

/// One writer of someone's decks at a time, and a device's pull waits for it: a change can't
/// commit with a number below what a pull has already handed out (ADR 0061).
pub async fn lock_owner(db: &Db, owner: Uuid) -> Result<()> {
    db.run("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))", &[&owner.to_string()]).await?;
    Ok(())
}

/// The deck or one of its cards changed: a new change number, so devices pull it again.
const MARK: &str = "UPDATE decks SET change_seq = nextval('sync_change_seq'), updated_at = $2 WHERE id = $1";

/// A headword as typed: trimmed and lowercased, then checked.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Text<1, 64>", into = "String")]
pub struct Headword(String);

impl TryFrom<Text<1, 64>> for Headword {
    type Error = &'static str;
    fn try_from(typed: Text<1, 64>) -> Result<Self, &'static str> {
        let word = typed.to_lowercase();
        if valid_headword(&word) { Ok(Self(word)) } else { Err("letters a-z, a phrase's words joined one by one") }
    }
}

impl From<Headword> for String {
    fn from(word: Headword) -> Self {
        word.0
    }
}

/// A whole card, checked.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardIn {
    pub headword: Headword,
    pub pos: Pos,
    pub translation: Text<1, 120>,
    pub example: Text<1, 300>,
    #[serde(default)]
    pub example_translation: Text<0, 300>,
    pub language: Option<CardLanguage>,
}

/// A card to put into a deck.
pub struct NewCard {
    /// Chosen by the device that made it.
    pub id: Option<String>,
    pub headword: String,
    pub pos: Pos,
    pub translation: String,
    pub example: String,
    pub example_translation: String,
    /// The sentence of the teacher's material it was drafted from.
    pub source_sentence: Option<String>,
}

impl From<CardIn> for NewCard {
    fn from(card: CardIn) -> Self {
        Self {
            id: None,
            headword: card.headword.0,
            pos: card.pos,
            translation: card.translation.into_inner(),
            example: card.example.into_inner(),
            example_translation: card.example_translation.into_inner(),
            source_sentence: None,
        }
    }
}

/// Cards at the end of a deck, in `language`, which the deck remembers. The caller has checked
/// for room and repeats. Returns each card's word: the course's own where it has it.
pub async fn append(db: &Db, deck_id: &str, language: &str, cards: &[NewCard], now: At) -> Result<Vec<String>> {
    const SQL: &str = "
        WITH card AS (
            SELECT * FROM unnest($3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::text[])
                WITH ORDINALITY AS c (id, headword, pos, translation, example, example_translation, source, key, n)
        ), course AS (
            SELECT DISTINCT ON (c.n) c.n, w.id FROM card c
            JOIN words w ON lower(w.headword) = c.headword AND w.pos = c.pos
            JOIN deck_words x ON x.word_id = w.id
            JOIN decks d ON d.id = x.deck_id AND d.kind = 'course' AND d.status = 'published'
            WHERE $11::bool
        ), made AS (
            INSERT INTO words (id, headword, pos, translation, also_accept, example, example_translation, language,
                owner_deck_id, source_sentence)
            SELECT c.id, c.headword, c.pos, c.translation, '{}', c.example, c.example_translation, $2, $1, c.source
            FROM card c WHERE NOT EXISTS (SELECT 1 FROM course WHERE course.n = c.n)
        ), placed AS (
            INSERT INTO deck_words (deck_id, word_id, position)
            SELECT $1, coalesce(course.id, c.id),
                c.n + (SELECT coalesce(max(position), 0) FROM deck_words WHERE deck_id = $1)
            FROM card c LEFT JOIN course ON course.n = c.n
        ), seen AS (
            INSERT INTO deck_seen_words (deck_id, key, headword) SELECT $1, key, headword FROM card ORDER BY n
            ON CONFLICT DO NOTHING
        ), marked AS (
            UPDATE decks SET change_seq = nextval('sync_change_seq'), updated_at = $12, explanation_language = $2
            WHERE id = $1
        )
        SELECT coalesce(course.id, c.id) FROM card c LEFT JOIN course ON course.n = c.n ORDER BY c.n";
    let each = |field: fn(&NewCard) -> &str| cards.iter().map(field).collect::<Vec<&str>>();
    let ids: Vec<String> = cards.iter().map(|card| card.id.clone().unwrap_or_else(|| new_id("t"))).collect();
    let sources: Vec<Option<&str>> = cards.iter().map(|card| card.source_sentence.as_deref()).collect();
    let keys: Vec<String> = cards.iter().map(|card| word_key(&card.headword)).collect();
    db.column(
        SQL,
        &[
            &deck_id,
            &language,
            &ids,
            &each(|card| &card.headword),
            &each(|card| card.pos.code()),
            &each(|card| &card.translation),
            &each(|card| &card.example),
            &each(|card| &card.example_translation),
            &sources,
            &keys,
            &(language == COURSE_LANGUAGE),
            &now,
        ],
    )
    .await
}

fn in_deck_already() -> Error {
    Error::conflict("word_in_deck", "This word is already in the deck")
}

pub fn deck_full() -> Error {
    Error::conflict("deck_full", format!("A deck holds at most {MOST_WORDS} words"))
}

/// A card typed into the deck; returns the word it became.
pub async fn add_card(db: &Db, deck: &Own, card: CardIn, now: At, id: Option<String>) -> Result<String> {
    const SQL: &str = "SELECT count(*), coalesce(bool_or(lower(w.headword) = $2), false)
        FROM deck_words x JOIN words w ON w.id = x.word_id WHERE x.deck_id = $1";
    let row = db.one(SQL, &[&deck.id, &card.headword.0]).await?;
    if row.try_get::<_, i64>(0)? >= MOST_WORDS as i64 {
        return Err(deck_full());
    }
    if row.try_get(1)? {
        return Err(in_deck_already());
    }
    let language = card.language.map_or(deck.explanation_language.as_str(), |language| language.code());
    let new = NewCard { id, ..card.into() };
    let word = append(db, &deck.id, language, &[new], now).await?.pop();
    word.ok_or_else(|| Error::internal("the card was not kept"))
}

record! {
    /// A deck's card as it stands, to be corrected.
    pub struct Card {
        pub id: String,
        pub headword: String,
        pub pos: String,
        pub translation: String,
        pub example: String,
        pub example_translation: String,
        pub language: String,
        /// The deck's own word: a course word isn't edited here.
        own: bool,
    }
}

pub async fn find_card(db: &Db, deck_id: &str, word_id: &str) -> Result<Option<Card>> {
    const SQL: &str = "SELECT w.id, w.headword, w.pos, w.translation, w.example, w.example_translation, w.language,
            w.owner_deck_id IS NOT DISTINCT FROM x.deck_id AS own
        FROM words w JOIN deck_words x ON x.word_id = w.id WHERE x.deck_id = $1 AND w.id = $2";
    db.first(SQL, &[&deck_id, &word_id]).await
}

async fn card(db: &Db, deck_id: &str, word_id: &str) -> Result<Card> {
    let missing = || Error::missing("word_not_found", "Word not found in this deck");
    find_card(db, deck_id, word_id).await?.ok_or_else(missing)
}

/// A deck's own card, corrected. What learners reported about it is then done.
pub async fn change_card(db: &Db, deck: &Own, card: &Card, to: &CardIn, now: At) -> Result<()> {
    if !card.own {
        return Err(Error::conflict("course_word", "A course word is not edited here"));
    }
    const SQL: &str = "
        WITH changed AS (
            UPDATE words SET headword = $3, pos = $4, translation = $5, example = $6, example_translation = $7,
                language = $8, version = version + 1, updated_at = $9
            WHERE id = $2 AND NOT EXISTS (SELECT 1 FROM deck_words x JOIN words w ON w.id = x.word_id
                WHERE x.deck_id = $1 AND w.id <> $2 AND lower(w.headword) = $3)
            RETURNING id
        ), marked AS (
            UPDATE decks SET change_seq = nextval('sync_change_seq'), updated_at = $9 WHERE id = $1
        ), resolved AS (
            UPDATE card_reports SET resolved_at = $9 WHERE word_id = $2 AND resolved_at IS NULL
        )
        SELECT id FROM changed";
    let language = to.language.map_or(card.language.as_str(), |language| language.code());
    let (headword, pos) = (&to.headword.0, to.pos.code());
    let (translation, example, meaning) = (&*to.translation, &*to.example, &*to.example_translation);
    let changed =
        db.opt(SQL, &[&deck.id, &card.id, headword, &pos, &translation, &example, &meaning, &language, &now]).await?;
    if changed.is_some() { Ok(()) } else { Err(in_deck_already()) }
}

/// A card out of the deck: no longer introduced. The deck's own word that nobody has met is
/// deleted; one somebody met stays, so they keep reviewing it.
pub async fn take_out(db: &Db, owner: Uuid, deck_id: &str, word_id: &str, now: At) -> Result<()> {
    const OUT: &str = "
        WITH marked AS (UPDATE decks SET change_seq = nextval('sync_change_seq'), updated_at = $4 WHERE id = $1),
        buried AS (
            INSERT INTO sync_tombstones (entity, entity_id, owner_id, deck_id, deleted_at)
            VALUES ('word', $2, $3, $1, $4) ON CONFLICT DO NOTHING)
        DELETE FROM deck_words WHERE deck_id = $1 AND word_id = $2";
    // A group's test can put a word on someone's ladder before any lesson meets it (ADR 0048).
    const UNMET: &str = "DELETE FROM words WHERE id = $2 AND owner_deck_id = $1
        AND NOT EXISTS (SELECT 1 FROM user_word_progress WHERE word_id = $2)
        AND NOT EXISTS (SELECT 1 FROM spelling_progress WHERE word_id = $2)";
    db.run(OUT, &[&deck_id, &word_id, &owner, &now]).await?;
    db.run(UNMET, &[&deck_id, &word_id]).await?;
    Ok(())
}

/// The deck for good (ADR 0019): its own words, everyone's progress and answers on them, its
/// unfinished lessons and its assignments. Finished lessons stay as history (their deck becomes
/// null), so answers on a course word linked into it keep counting.
pub async fn drop_deck(db: &Db, owner: Uuid, deck_id: &str, now: At) -> Result<()> {
    // Unfinished lessons of this deck, or that would still show one of its words (spelling covers
    // today's words from any deck), can't be resumed.
    const LESSONS: &str = "DELETE FROM learning_sessions s WHERE s.completed_at IS NULL AND (s.deck_id = $1 OR EXISTS (
        SELECT 1 FROM words w WHERE w.owner_deck_id = $1
            AND s.plan @> jsonb_build_array(jsonb_build_object('word_id', w.id))))";
    const BURY: &str = "INSERT INTO sync_tombstones (entity, entity_id, owner_id, deleted_at)
        VALUES ('deck', $1, $2, $3) ON CONFLICT DO NOTHING";
    db.run(BURY, &[&deck_id, &owner, &now]).await?;
    db.run(LESSONS, &[&deck_id]).await?;
    for sql in [
        "DELETE FROM review_attempts WHERE word_id IN (SELECT id FROM words WHERE owner_deck_id = $1)",
        "DELETE FROM user_word_progress WHERE word_id IN (SELECT id FROM words WHERE owner_deck_id = $1)",
        "DELETE FROM spelling_progress WHERE word_id IN (SELECT id FROM words WHERE owner_deck_id = $1)",
        // Its rows in deck_words, its assignments and its own words go with it.
        "DELETE FROM decks WHERE id = $1",
    ] {
        db.run(sql, &[&deck_id]).await?;
    }
    Ok(())
}

pub async fn retitle(db: &Db, deck_id: &str, title: &str, now: At) -> Result<()> {
    const SQL: &str = "UPDATE decks SET title = $2, version = version + 1, change_seq = nextval('sync_change_seq'),
        updated_at = $3 WHERE id = $1";
    db.run(SQL, &[&deck_id, &title, &now]).await?;
    Ok(())
}

/// A deck about to be made.
pub struct NewDeck<'a> {
    /// Chosen by the device that made it.
    pub id: Option<&'a str>,
    pub title: &'a str,
    pub language: Option<CardLanguage>,
    pub reading_ref: Option<&'a str>,
}

/// A deck of the learner's own; returns its id.
pub async fn new_deck(db: &Db, user: &User, deck: NewDeck<'_>, now: At) -> Result<String> {
    const SQL: &str = "INSERT INTO decks (id, title, description, learning_language, explanation_language, status,
            content_version, level_order, kind, owner_id, reading_ref, created_at, updated_at)
        SELECT $1::text, $2::text, '', 'en', $3::text, 'draft', 1, 0, 'user', $4::uuid, $5::text, $6::timestamptz, $6
        WHERE (SELECT count(*) FROM decks WHERE owner_id = $4) < $7::int8";
    let id = deck.id.map_or_else(|| new_id("g"), str::to_owned);
    let language = deck.language.map(CardLanguage::code).or(user.language.as_deref()).unwrap_or(COURSE_LANGUAGE);
    let made = db.run(SQL, &[&id, &deck.title, &language, &user.id, &deck.reading_ref, &now, &MOST_DECKS]).await?;
    if made == 0 { Err(Error::conflict("too_many_decks", "Too many decks")) } else { Ok(id) }
}

// --- the routes ---

type Title = Text<2, 80>;

/// Begins a change of my deck.
async fn changing(cx: &Cx, deck_id: &str) -> Result<Own> {
    cx.db.begin();
    lock_owner(&cx.db, cx.user.id).await?;
    own(&cx.db, cx.user.id, deck_id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDeckIn {
    title: Title,
    language: Option<CardLanguage>,
}

pub async fn create(cx: Cx, Body(body): Body<NewDeckIn>) -> Result<(StatusCode, Json<DeckOut>)> {
    cx.db.begin();
    lock_owner(&cx.db, cx.user.id).await?;
    let deck = NewDeck { id: None, title: &body.title, language: body.language, reading_ref: None };
    let id = new_deck(&cx.db, &cx.user, deck, At(cx.now)).await?;
    Ok((StatusCode::CREATED, kept(&cx, &id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameIn {
    title: Title,
}

pub async fn rename(cx: Cx, Path(deck_id): Path<Id>, Body(body): Body<RenameIn>) -> Result<Json<DeckOut>> {
    let deck = changing(&cx, &deck_id).await?;
    retitle(&cx.db, &deck.id, &body.title, At(cx.now)).await?;
    kept(&cx, &deck.id).await
}

pub async fn remove(cx: Cx, Path(deck_id): Path<Id>) -> Result<StatusCode> {
    let deck = changing(&cx, &deck_id).await?;
    drop_deck(&cx.db, cx.user.id, &deck.id, At(cx.now)).await?;
    cx.db.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_word(
    cx: Cx,
    Path(deck_id): Path<Id>,
    Body(card): Body<CardIn>,
) -> Result<(StatusCode, Json<DeckOut>)> {
    let deck = changing(&cx, &deck_id).await?;
    add_card(&cx.db, &deck, card, At(cx.now), None).await?;
    Ok((StatusCode::CREATED, kept(&cx, &deck.id).await?))
}

pub async fn edit_word(
    cx: Cx,
    Path((deck_id, word_id)): Path<(Id, Id)>,
    Body(to): Body<CardIn>,
) -> Result<Json<DeckOut>> {
    let deck = changing(&cx, &deck_id).await?;
    let from = card(&cx.db, &deck.id, &word_id).await?;
    change_card(&cx.db, &deck, &from, &to, At(cx.now)).await?;
    kept(&cx, &deck.id).await
}

pub async fn remove_word(cx: Cx, Path((deck_id, word_id)): Path<(Id, Id)>) -> Result<Json<DeckOut>> {
    let deck = changing(&cx, &deck_id).await?;
    let word = card(&cx.db, &deck.id, &word_id).await?;
    take_out(&cx.db, cx.user.id, &deck.id, &word.id, At(cx.now)).await?;
    kept(&cx, &deck.id).await
}

/// Shown to devices as changed, without a change of its words.
pub async fn mark(db: &Db, deck_id: &str, now: At) -> Result<()> {
    db.run(MARK, &[&deck_id, &now]).await?;
    Ok(())
}
