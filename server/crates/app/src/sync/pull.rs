//! My decks as they are on the server, for a device: those changed since it last asked.

use super::KEPT;
use crate::decks::write::lock_owner;
use axum::Json;
use serde::{Deserialize, Serialize};
use slovar_kit::input::Query;
use slovar_kit::{At, Cx, Error, Result, record, together};
use std::collections::HashMap;

record! {
    #[derive(Serialize)]
    struct Card {
        id: String,
        headword: String,
        pos: String,
        translation: String,
        example: String,
        example_translation: String,
        language: String,
        version: i32,
        position: i32,
        from_course: bool,
    }
}

record! {
    #[derive(Serialize)]
    struct Deck {
        id: String,
        title: String,
        language: String,
        status: String,
        version: i32,
        created_at: At,
        reading_ref: Option<String>,
    }
}

#[derive(Serialize)]
struct DeckOut {
    #[serde(flatten)]
    deck: Deck,
    cards: Vec<Card>,
}

#[derive(Serialize)]
pub struct Pulled {
    /// Sent back next time: only what changed after it comes.
    cursor: i64,
    /// Every deck of mine, not only the changed ones: the device replaces what it has.
    full: bool,
    decks: Vec<DeckOut>,
    deleted_decks: Vec<String>,
    pulled_at: At,
}

#[derive(Deserialize)]
pub struct Since {
    #[serde(default)]
    cursor: i64,
    pulled_at: Option<At>,
}

/// Everything when the device has nothing yet, or was away longer than deletions are remembered.
pub async fn pull(cx: Cx, Query(since): Query<Since>) -> Result<Json<Pulled>> {
    if since.cursor < 0 {
        return Err(Error::invalid("invalid_request", "Invalid fields: cursor"));
    }
    let full = since.cursor == 0 || since.pulled_at.is_none_or(|at| cx.now.duration_since(at.0) > KEPT);
    let after = if full { -1 } else { since.cursor };
    let (db, me) = (&cx.db, cx.user.id);
    // Waits for any change of mine still being written, so none can slip under the cursor: with
    // the lock held, every change of mine numbered up to the last is committed.
    db.begin();
    lock_owner(db, me).await?;
    const DECKS: &str = "SELECT id, title, explanation_language AS language, status, version, created_at, reading_ref
        FROM decks WHERE kind = 'user' AND owner_id = $1 AND change_seq > $2 ORDER BY created_at, id";
    const CARDS: &str = "SELECT x.deck_id, w.id, w.headword, w.pos, w.translation, w.example, w.example_translation,
            w.language, w.version, x.position, w.owner_deck_id IS DISTINCT FROM x.deck_id AS from_course
        FROM decks d JOIN deck_words x ON x.deck_id = d.id JOIN words w ON w.id = x.word_id
        WHERE d.kind = 'user' AND d.owner_id = $1 AND d.change_seq > $2 ORDER BY x.deck_id, x.position";
    const DELETED: &str = "SELECT entity_id FROM sync_tombstones
        WHERE owner_id = $1 AND entity = 'deck' AND change_seq > $2 AND NOT $3";
    let (last, decks, cards, deleted_decks) = together!(
        db.value::<i64>("SELECT last_value FROM sync_change_seq", &[]),
        db.all::<Deck>(DECKS, &[&me, &after]),
        db.rows(CARDS, &[&me, &after]),
        db.column::<String>(DELETED, &[&me, &after, &full]),
    )?;
    db.commit().await?;
    let mut by_deck: HashMap<String, Vec<Card>> = HashMap::new();
    for row in &cards {
        by_deck.entry(row.try_get("deck_id")?).or_default().push(slovar_kit::db::Record::read(row)?);
    }
    let decks = decks.into_iter().map(|deck| DeckOut { cards: by_deck.remove(&deck.id).unwrap_or_default(), deck });
    Ok(Json(Pulled {
        cursor: last.max(since.cursor),
        full,
        decks: decks.collect(),
        deleted_decks,
        pulled_at: At(cx.now),
    }))
}
