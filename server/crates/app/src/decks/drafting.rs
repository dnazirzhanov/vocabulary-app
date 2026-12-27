//! Cards made by a model, saved into the deck (ADR 0018, 0019). The text sent is read once and not
//! kept; each card keeps only its own sentence. What can't be saved is reported, never dropped in
//! silence. No database connection is held while the model writes.

use super::draft::{Card, Drafter, Level, Pos, Provider};
use super::write::{NewCard, append, deck_full, lock_owner};
use super::{DeckOut, Id, MOST_PHOTOS, MOST_WORDS, Own, own, shown_one};
use crate::me::CardLanguage;
use axum::Json;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use slovar_core::cards::{flags, tidy_headword, topic_key, valid_headword, word_key};
use slovar_kit::input::{Int, Path, Text};
use slovar_kit::limits::{DAY, Limit};
use slovar_kit::{At, Body, Cx, Error, Result, together};
use std::collections::HashSet;

/// Each draft costs a model call.
pub const DRAFTS: Limit = Limit {
    name: "generations",
    window: DAY,
    code: "generation_limit",
    message: "Too many drafts today; try again tomorrow",
};

/// A topic asks at most twice, and shows the model at most this many of the deck's words to avoid
/// (about 3 tokens each; any it repeats beyond them are still dropped by key).
const TOPIC_CALLS: usize = 2;
const MOST_AVOIDED: usize = 600;

#[derive(Serialize)]
pub struct Generated {
    deck: DeckOut,
    added: usize,
    skipped: Vec<Skipped>,
    provider: Provider,
}

#[derive(Serialize)]
struct Skipped {
    headword: String,
    /// duplicate (the deck has had it), invalid (not a headword we can spell), too_long.
    reason: &'static str,
}

/// Who drafts, where the day's drafts aren't counted.
pub fn provider_uncounted(cx: &Cx, headers: &HeaderMap) -> Result<Provider> {
    Provider::of(&cx.settings, headers.get("x-dev-generation").is_some_and(|asked| asked == "demo"))
}

/// Counts one more draft and says who makes it; also for other features that ask the model.
pub fn provider(cx: &Cx, headers: &HeaderMap) -> Result<Provider> {
    cx.count(&DRAFTS, cx.settings.generations_per_day)?;
    provider_uncounted(cx, headers)
}

/// What the deck has.
struct Contents {
    deck: Own,
    /// The words in it now, lowercase.
    present: Vec<String>,
    /// Every word it has had, removed ones too: the model won't bring one again.
    seen: Vec<String>,
}

impl Contents {
    async fn read(cx: &Cx, deck_id: &str) -> Result<Self> {
        const PRESENT: &str =
            "SELECT lower(w.headword) FROM deck_words x JOIN words w ON w.id = x.word_id WHERE x.deck_id = $1";
        let (deck, present, seen) = together!(
            own(&cx.db, cx.user.id, deck_id),
            cx.db.column(PRESENT, &[&deck_id]),
            cx.db.column("SELECT headword FROM deck_seen_words WHERE deck_id = $1", &[&deck_id]),
        )?;
        Ok(Self { deck, present, seen })
    }

    fn room(&self) -> Result<usize> {
        match MOST_WORDS.saturating_sub(self.present.len()) {
            0 => Err(deck_full()),
            room => Ok(room),
        }
    }
}

fn drafter(cx: &Cx, provider: Provider, deck: &Own, level: Level, chosen: Option<CardLanguage>) -> Drafter {
    let language = chosen.unwrap_or_else(|| CardLanguage::of(Some(&deck.explanation_language)));
    Drafter { app: cx.app.clone(), settings: cx.settings.clone(), provider, language, level }
}

/// Drafted cards, checked by plain code.
#[derive(Default)]
struct Checked {
    good: Vec<NewCard>,
    skipped: Vec<Skipped>,
    /// Words the deck has had.
    repeats: Vec<String>,
}

impl Checked {
    /// Takes cards up to `wanted` in all; those past it are the over-ask's spare, unreported.
    fn take(&mut self, cards: Vec<Card>, taken: &mut HashSet<String>, wanted: usize) {
        let long = |text: &str, most: usize| text.chars().count() > most;
        for card in cards {
            if self.good.len() >= wanted {
                break;
            }
            let headword = tidy_headword(&card.headword);
            let short = |text: &str| text.chars().take(64).collect();
            if !valid_headword(&headword) {
                self.skipped.push(Skipped { headword: short(&card.headword), reason: "invalid" });
            } else if taken.contains(&word_key(&headword)) {
                self.repeats.push(headword);
            } else if long(&headword, 64)
                || long(&card.translation, 120)
                || long(&card.example, 300)
                || card.translation.trim().is_empty()
                || card.example.trim().is_empty()
            {
                self.skipped.push(Skipped { headword: short(&headword), reason: "too_long" });
            } else {
                taken.insert(word_key(&headword));
                let source = card.source_sentence.trim();
                self.good.push(NewCard {
                    id: None,
                    headword,
                    pos: card.pos,
                    translation: card.translation.trim().to_owned(),
                    example: card.example.trim().to_owned(),
                    example_translation: card.example_translation.trim().chars().take(300).collect(),
                    source_sentence: (!source.is_empty()).then(|| source.to_owned()),
                });
            }
        }
    }

    fn report_repeats(&mut self) {
        let repeats = std::mem::take(&mut self.repeats);
        self.skipped.extend(repeats.into_iter().map(|headword| Skipped { headword, reason: "duplicate" }));
    }
}

/// Puts the cards in the deck as it is by now: whatever arrived while the model wrote stays.
async fn keep(
    cx: &Cx,
    drafter: &Drafter,
    deck_id: &str,
    mut cards: Checked,
    also: impl AsyncFnOnce(&Cx) -> Result<()>,
) -> Result<Json<Generated>> {
    cx.db.begin();
    lock_owner(&cx.db, cx.user.id).await?;
    let now = Contents::read(cx, deck_id).await?;
    let present: HashSet<String> = now.present.iter().map(|word| word_key(word)).collect();
    cards.good.retain(|card| !present.contains(&word_key(&card.headword)));
    cards.good.truncate(MOST_WORDS.saturating_sub(now.present.len()));
    append(&cx.db, deck_id, drafter.language.code(), &cards.good, At(cx.now)).await?;
    also(cx).await?;
    let (_, deck) = together!(cx.db.commit(), shown_one(&cx.db, deck_id, None))?;
    Ok(Json(Generated { deck, added: cards.good.len(), skipped: cards.skipped, provider: drafter.provider }))
}

/// A teacher's lesson material to draft cards from.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextIn {
    text: Text<20, 20_000>,
    #[serde(default = "ten")]
    count: Int<1, 50>,
    #[serde(default)]
    level: Level,
    /// Photos the text was read from in the browser (ADR 0029).
    #[serde(default = "none")]
    photos: Int<0, 4>,
    language: Option<CardLanguage>,
}

fn ten<const LOW: i64, const HIGH: i64>() -> Int<LOW, HIGH> {
    Int(10)
}

fn none() -> Int<0, 4> {
    Int(0)
}

pub async fn from_text(
    mut cx: Cx,
    headers: HeaderMap,
    Path(deck_id): Path<Id>,
    Body(body): Body<TextIn>,
) -> Result<Json<Generated>> {
    let provider = provider(&cx, &headers)?;
    let before = Contents::read(&cx, &deck_id).await?;
    let photos = body.photos.0 as i16;
    if before.deck.photos_used + photos > MOST_PHOTOS {
        return Err(Error::conflict("photo_limit", format!("A deck takes at most {MOST_PHOTOS} photos in all")));
    }
    let wanted = before.room()?.min(body.count.0 as usize);
    let drafter = drafter(&cx, provider, &before.deck, body.level, body.language);
    let drafted = cx.outside(drafter.read_text(&body.text, wanted, &before.seen)).await?;
    let mut cards = Checked::default();
    cards.take(drafted, &mut before.seen.iter().map(|word| word_key(word)).collect(), wanted);
    cards.report_repeats();
    // Photos count once the draft has succeeded.
    keep(&cx, &drafter, &deck_id, cards, async |cx| {
        let sql = "UPDATE decks SET photos_used = photos_used + $2 WHERE id = $1";
        cx.db.run(sql, &[&&*deck_id, &photos]).await.map(drop)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordsIn {
    words: Vec<Text<1, 64>>,
    #[serde(default)]
    level: Level,
    language: Option<CardLanguage>,
}

pub async fn from_words(
    mut cx: Cx,
    headers: HeaderMap,
    Path(deck_id): Path<Id>,
    Body(body): Body<WordsIn>,
) -> Result<Json<Generated>> {
    if !(1..=20).contains(&body.words.len()) {
        return Err(Error::invalid("invalid_request", "Invalid fields: words"));
    }
    let provider = provider(&cx, &headers)?;
    let before = Contents::read(&cx, &deck_id).await?;
    let room = before.room()?;
    // One card per word, however it was typed, before paying for it.
    let mut named = HashSet::new();
    let words = body.words.into_iter().map(Text::into_inner);
    let words: Vec<String> = words.filter(|word| named.insert(tidy_headword(word))).collect();
    let drafter = drafter(&cx, provider, &before.deck, body.level, body.language);
    let drafted = cx.outside(drafter.fill_words(&words)).await?;
    // Named on purpose: only a word in the deck now is a repeat; one taken out may come back.
    let mut cards = Checked::default();
    cards.take(drafted, &mut before.present.iter().map(|word| word_key(word)).collect(), room);
    cards.report_repeats();
    keep(&cx, &drafter, &deck_id, cards, async |_| Ok(())).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicIn {
    topic: Text<2, 80>,
    #[serde(default = "ten")]
    count: Int<1, 20>,
    #[serde(default)]
    level: Level,
    language: Option<CardLanguage>,
}

/// Asked day after day, a topic deck keeps growing. The model is told the words to avoid and asked
/// for a few more than wanted, since it sometimes repeats one anyway.
pub async fn from_topic(
    mut cx: Cx,
    headers: HeaderMap,
    Path(deck_id): Path<Id>,
    Body(body): Body<TopicIn>,
) -> Result<Json<Generated>> {
    let provider = provider(&cx, &headers)?;
    let before = Contents::read(&cx, &deck_id).await?;
    let wanted = before.room()?.min(body.count.0 as usize);
    let drafter = drafter(&cx, provider, &before.deck, body.level, body.language);
    let mut taken: HashSet<String> = before.seen.iter().map(|word| word_key(word)).collect();
    let mut avoid = before.seen[before.seen.len().saturating_sub(MOST_AVOIDED)..].to_vec();
    let mut cards = Checked::default();
    cx.outside(async {
        for _ in 0..TOPIC_CALLS {
            let missing = wanted - cards.good.len();
            let spare = (missing * 3).div_ceil(10).max(3);
            let drafted = drafter.on_topic(&body.topic, missing + spare, &avoid).await?;
            let nothing = drafted.is_empty();
            avoid.extend(drafted.iter().map(|card| card.headword.clone()));
            cards.take(drafted, &mut taken, wanted);
            if nothing || cards.good.len() >= wanted {
                break;
            }
        }
        Ok(())
    })
    .await?;
    if cards.good.len() < wanted {
        cards.report_repeats();
    }
    // Offered next time; the latest wording and use win.
    keep(&cx, &drafter, &deck_id, cards, async |cx| {
        const SQL: &str = "INSERT INTO deck_topics (deck_id, key, topic, used_at) VALUES ($1, $2, $3, $4)
            ON CONFLICT (deck_id, key) DO UPDATE SET topic = excluded.topic, used_at = excluded.used_at";
        cx.db.run(SQL, &[&&*deck_id, &topic_key(&body.topic), &&*body.topic, &At(cx.now)]).await.map(drop)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestIn {
    headword: Text<1, 64>,
    #[serde(default)]
    level: Level,
    language: Option<CardLanguage>,
}

#[derive(Serialize)]
pub struct Suggested {
    headword: String,
    pos: Pos,
    translation: String,
    example: String,
    example_translation: String,
    flags: Vec<&'static str>,
    provider: Provider,
}

/// One card filled in for the form; nothing is saved until the learner adds it.
pub async fn suggest(
    mut cx: Cx,
    headers: HeaderMap,
    Path(deck_id): Path<Id>,
    Body(body): Body<SuggestIn>,
) -> Result<Json<Suggested>> {
    let provider = provider(&cx, &headers)?;
    let deck = own(&cx.db, cx.user.id, &deck_id).await?;
    let drafter = drafter(&cx, provider, &deck, body.level, body.language);
    let words = [body.headword.into_inner()];
    let card = cx.outside(drafter.fill_words(&words)).await?.into_iter().next();
    let card = card.ok_or_else(|| Error::invalid("generation_refused", "No card could be made for this word"))?;
    let headword = tidy_headword(&card.headword);
    let short = |text: &str, most: usize| text.trim().chars().take(most).collect::<String>();
    Ok(Json(Suggested {
        flags: flags(&headword, &card.translation, &card.example, drafter.language.code(), &card.example_translation),
        headword,
        pos: card.pos,
        translation: short(&card.translation, 120),
        example: short(&card.example, 300),
        example_translation: short(&card.example_translation, 300),
        provider,
    }))
}
