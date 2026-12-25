//! A lesson's queue (ADR 0012): due reviews, then new words; a card forgotten or hard while being
//! learned comes back a few cards later. A spelling lesson (ADR 0016) is one card per word.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const REVIEW_CARDS: i64 = 30;
pub const HARD_CARDS: i64 = 10;
/// A card due again within this comes back in the same lesson (Anki's learning steps).
pub const REQUEUE_WITHIN_SECONDS: i64 = 20 * 60;
const MAX_SHOWINGS: usize = 4;
const REQUEUE_GAP: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Spelling,
    /// Every flashcard, whatever an older version of the app called it.
    #[default]
    #[serde(other)]
    Card,
}

/// One exercise as `learning_sessions.plan` stores it: with its answer key, never sent as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: Kind,
    pub word_id: String,
    /// The word's first showing ever: introduced, not recalled.
    #[serde(default)]
    pub new: bool,
    /// Spelling: the letter bank as shown, fixed when planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<Vec<String>>,
    /// Spelling: the one slot whose letter was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<usize>,
}

impl Step {
    pub fn card(n: usize, word_id: &str, new: bool) -> Self {
        Self { id: format!("c{n}"), kind: Kind::Card, word_id: word_id.to_owned(), new, tiles: None, hint: None }
    }

    pub fn is_spelling(&self) -> bool {
        self.kind == Kind::Spelling
    }
}

/// The next words of the deck not met yet, in its order.
pub fn pick_new(deck: &[String], met: &HashSet<String>, limit: usize) -> Vec<String> {
    deck.iter().filter(|word| !met.contains(*word)).take(limit).cloned().collect()
}

pub fn plan_cards(due: &[String], new: &[String]) -> Vec<Step> {
    let due = due.iter().map(|word| (word, false));
    let new = new.iter().map(|word| (word, true));
    due.chain(new).enumerate().map(|(n, (word, new))| Step::card(n + 1, word, new)).collect()
}

/// A card per word, in the order given; `bank` makes a card's letters.
pub fn plan_spelling(words: &[String], mut bank: impl FnMut(&str) -> Vec<String>) -> Vec<Step> {
    words
        .iter()
        .enumerate()
        .map(|(n, word)| Step {
            id: format!("s{}", n + 1),
            kind: Kind::Spelling,
            word_id: word.clone(),
            new: false,
            tiles: Some(bank(word)),
            hint: None,
        })
        .collect()
}

/// Puts another showing of `word_id` a few cards after the one answered; returns its place, or
/// `None` when the card was shown enough this lesson.
pub fn requeue(plan: &mut Vec<Step>, answered: usize, word_id: &str) -> Option<usize> {
    let shown = plan.iter().filter(|step| step.word_id == word_id && !step.is_spelling()).count();
    if shown >= MAX_SHOWINGS {
        return None;
    }
    let again = Step::card(plan.len() + 1, word_id, false);
    let place = plan.len().min(answered + 1 + REQUEUE_GAP);
    plan.insert(place, again);
    Some(place)
}
