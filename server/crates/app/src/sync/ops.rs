//! The operations a device sends, and what each does.

use crate::card_reports::{self, Reason, Report};
use crate::decks::write::{self, CardIn, NewDeck};
use crate::decks::{Own, ReadingRef, find_own, is_uuid};
use crate::me::{self, CardLanguage, Changes};
use crate::reading::answers::{self, AnswerIn};
use crate::study::device::{Answer, Desk, Finish, Taken};
use crate::study::{pace, shelf};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use slovar_core::days;
use slovar_kit::input::{Int, Text};
use slovar_kit::{At, Cx, Error, Result};
use std::borrow::Cow;
use uuid::Uuid;

/// An id a device made: never guessable, never another's.
#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct Made<const PREFIX: char>(String);

impl<const PREFIX: char> TryFrom<String> for Made<PREFIX> {
    type Error = &'static str;
    fn try_from(id: String) -> Result<Self, &'static str> {
        let good = id.strip_prefix(PREFIX).and_then(|id| id.strip_prefix('-')).is_some_and(is_uuid);
        if good { Ok(Self(id)) } else { Err("an id made by a device") }
    }
}

type Id = Text<1, 64>;

macro_rules! ops {
    ($($(#[$meta:meta])* $kind:literal $name:ident { $($(#[$field_meta:meta])* $field:ident : $of:ty),* $(,)? })*) => {
        $($(#[$meta])* #[derive(Debug, Deserialize)] #[serde(deny_unknown_fields)]
        pub struct $name { op_id: Uuid, $($(#[$field_meta])* $field: $of,)* })*

        #[derive(Debug, Deserialize)]
        #[serde(tag = "kind")]
        pub enum Op {
            $(#[serde(rename = $kind)] $name($name),)*
            #[serde(rename = "study.answer")] StudyAnswer(Answer),
            #[serde(rename = "study.finish")] StudyFinish(Finish),
        }

        impl Op {
            pub fn id(&self) -> Uuid {
                match self {
                    $(Self::$name(op) => op.op_id,)*
                    Self::StudyAnswer(op) => op.op_id,
                    Self::StudyFinish(op) => op.op_id,
                }
            }

            pub fn kind(&self) -> &'static str {
                match self {
                    $(Self::$name(_) => $kind,)*
                    Self::StudyAnswer(_) => "study.answer",
                    Self::StudyFinish(_) => "study.finish",
                }
            }
        }
    };
}

ops! {
    "deck.create" DeckCreate {
        deck_id: Made<'g'>, title: Text<2, 80>, language: Option<CardLanguage>, reading_ref: Option<ReadingRef>
    }
    "deck.rename" DeckRename {
        deck_id: Id,
        title: Text<2, 80>,
        /// The title the device had: anything else here is someone else's change.
        base_title: String,
    }
    "deck.delete" DeckDelete { deck_id: Id }
    "card.create" CardCreate { deck_id: Id, word_id: Made<'t'>, card: CardIn }
    "card.update" CardUpdate {
        deck_id: Id,
        word_id: Id,
        fields: CardFields,
        /// Each changed field as the device had it before.
        base: CardFields,
    }
    "card.delete" CardDelete { deck_id: Id, word_id: Id }
    /// The promise and its pause stay online only: «from tomorrow» is the server's day (ADR 0039).
    "me.update" Settings { fields: Changes, base: Map<String, Value> }
    "card.report" ReportCard {
        deck_id: Id, word_id: Id, reason: Reason, note: Option<Text<0, 300>>, reported_at: At
    }
    /// «Ещё N слов», pressed on the device: more new words in a deck on that day.
    "pace.extra" MoreWords { deck_id: Id, words: Int<1, 100>, added_at: At }
    "reading.answer" ReadingAnswer {
        question_ref: Text<0, 80>,
        #[serde(default)] text: Text<0, 10_000>,
        choice: Option<Int<0, 9>>,
        answered_at: At,
    }
}

/// The fields changed; checked whole once merged with the rest of the card.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CardFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    headword: Option<Text<0, 300>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pos: Option<Text<0, 300>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    translation: Option<Text<0, 300>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    example: Option<Text<0, 300>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    example_translation: Option<Text<0, 300>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<CardLanguage>,
}

#[derive(Debug, Serialize)]
pub struct Done {
    op_id: Uuid,
    /// applied, duplicate, conflict, gone or rejected.
    status: &'static str,
    /// Why it was rejected.
    code: Option<Cow<'static, str>>,
    /// Each field changed elsewhere since the device's copy, with both values; the others were
    /// applied.
    conflicts: Option<Map<String, Value>>,
    /// The word a new card is, when not the device's own (a course word, linked).
    word_id: Option<String>,
}

impl Done {
    fn is(op_id: Uuid, status: &'static str) -> Self {
        Self { op_id, status, code: None, conflicts: None, word_id: None }
    }

    pub fn rejected(op_id: Uuid, code: Cow<'static, str>) -> Self {
        Self { code: Some(code), ..Self::is(op_id, "rejected") }
    }

    fn merged(op_id: Uuid, merge: Merge) -> Self {
        if !merge.conflicts.is_empty() {
            return Self { conflicts: Some(merge.conflicts), ..Self::is(op_id, "conflict") };
        }
        Self::is(op_id, if merge.changes.is_empty() { "duplicate" } else { "applied" })
    }

    fn taken(op_id: Uuid, taken: Taken) -> Self {
        match taken {
            Taken::Applied => Self::is(op_id, "applied"),
            Taken::Duplicate => Self::is(op_id, "duplicate"),
            Taken::Refused(code) => Self::rejected(op_id, code.into()),
        }
    }
}

struct Merge {
    changes: Map<String, Value>,
    conflicts: Map<String, Value>,
}

/// Three-way, per field: one already as wanted needs nothing; one still as the device last saw it
/// takes the device's value; one changed elsewhere meanwhile is a conflict, left as it is here.
fn merge(current: &Map<String, Value>, wanted: Map<String, Value>, base: &Map<String, Value>) -> Merge {
    let mut merge = Merge { changes: Map::new(), conflicts: Map::new() };
    for (field, mine) in wanted {
        let server = current.get(&field).cloned().unwrap_or(Value::Null);
        if server == mine {
            continue;
        }
        if base.get(&field) == Some(&server) {
            merge.changes.insert(field, mine);
        } else {
            merge.conflicts.insert(field, json!({"mine": mine, "server": server}));
        }
    }
    merge
}

fn fields(value: impl Serialize) -> Result<Map<String, Value>> {
    match serde_json::to_value(value)? {
        Value::Object(fields) => Ok(fields),
        _ => Err(Error::internal("not an object")),
    }
}

async fn buried(cx: &Cx, entity: &str, id: &str) -> Result<Option<Uuid>> {
    const SQL: &str = "SELECT owner_id FROM sync_tombstones WHERE entity = $1 AND entity_id = $2";
    Ok(cx.db.opt(SQL, &[&entity, &id]).await?.map(|row| row.try_get(0)).transpose()?)
}

/// My deck, or what the device should hear instead: gone (deleted), or not mine.
async fn my_deck(cx: &Cx, op_id: Uuid, deck_id: &str) -> Result<Result<Own, Done>> {
    if let Some(deck) = find_own(&cx.db, cx.user.id, deck_id).await? {
        return Ok(Ok(deck));
    }
    let gone = buried(cx, "deck", deck_id).await?.is_some();
    Ok(Err(if gone { Done::is(op_id, "gone") } else { Done::rejected(op_id, "deck_not_found".into()) }))
}

/// A device's clock ahead of the server's counts as now.
fn moment(cx: &Cx, at: At) -> At {
    At(at.0.min(cx.now))
}

pub async fn apply(cx: &mut Cx, ops: &[Op], desk: &mut Option<Desk>) -> Result<Done> {
    let op = &ops[0];
    if let Op::StudyAnswer(_) | Op::StudyFinish(_) = op {
        let desk = match desk {
            Some(desk) => desk,
            None => {
                let answers: Vec<&Answer> =
                    ops.iter().filter_map(|op| if let Op::StudyAnswer(a) = op { Some(a) } else { None }).collect();
                let ends: Vec<&Finish> =
                    ops.iter().filter_map(|op| if let Op::StudyFinish(f) = op { Some(f) } else { None }).collect();
                desk.insert(Desk::read(cx, &answers, &ends).await?)
            }
        };
        let taken = match op {
            Op::StudyAnswer(answer) => desk.answer(cx, answer).await?,
            Op::StudyFinish(end) => desk.finish(cx, end).await?,
            _ => unreachable!("matched above"),
        };
        return Ok(Done::taken(op.id(), taken));
    }
    // It may change what the desk holds.
    *desk = None;
    match op {
        Op::DeckCreate(op) => create_deck(cx, op).await,
        Op::DeckRename(op) => rename(cx, op).await,
        Op::DeckDelete(op) => delete_deck(cx, op).await,
        Op::CardCreate(op) => create_card(cx, op).await,
        Op::CardUpdate(op) => update_card(cx, op).await,
        Op::CardDelete(op) => delete_card(cx, op).await,
        Op::Settings(op) => settings(cx, op).await,
        Op::ReportCard(op) => {
            let report = Report {
                deck_id: op.deck_id.clone(),
                word_id: op.word_id.clone(),
                reason: op.reason,
                note: op.note.clone(),
            };
            card_reports::keep(cx, &report, moment(cx, op.reported_at).0).await?;
            Ok(Done::is(op.op_id, "applied"))
        }
        Op::MoreWords(op) => {
            let deck = shelf::visible(&cx.db, &cx.settings, &cx.user, &op.deck_id).await?;
            let day = days::local_date(moment(cx, op.added_at).0, &cx.user.zone());
            pace::extend(&cx.db, &cx.user, &deck.id, op.words.0, day).await?;
            Ok(Done::is(op.op_id, "applied"))
        }
        Op::ReadingAnswer(op) => {
            let given = AnswerIn { question_ref: op.question_ref.clone(), text: op.text.clone(), choice: op.choice };
            answers::answer(&cx.db, cx.user.id, &given, moment(cx, op.answered_at)).await?;
            Ok(Done::is(op.op_id, "applied"))
        }
        Op::StudyAnswer(_) | Op::StudyFinish(_) => unreachable!("answered above"),
    }
}

async fn create_deck(cx: &Cx, op: &DeckCreate) -> Result<Done> {
    const SQL: &str = "SELECT kind = 'user' AND owner_id IS NOT DISTINCT FROM $2 FROM decks WHERE id = $1";
    if let Some(row) = cx.db.opt(SQL, &[&op.deck_id.0, &cx.user.id]).await? {
        // Never say whose it is: someone else's id looks like any taken one.
        let mine: bool = row.try_get(0)?;
        return Ok(if mine { Done::is(op.op_id, "duplicate") } else { Done::rejected(op.op_id, "id_taken".into()) });
    }
    if buried(cx, "deck", &op.deck_id.0).await?.is_some() {
        return Ok(Done::is(op.op_id, "gone"));
    }
    let deck = NewDeck {
        id: Some(&op.deck_id.0),
        title: &op.title,
        language: op.language,
        reading_ref: op.reading_ref.as_ref().map(|reading| reading.0.as_str()),
    };
    write::new_deck(&cx.db, &cx.user, deck, At(cx.now)).await?;
    Ok(Done::is(op.op_id, "applied"))
}

async fn rename(cx: &Cx, op: &DeckRename) -> Result<Done> {
    let deck = match my_deck(cx, op.op_id, &op.deck_id).await? {
        Ok(deck) => deck,
        Err(done) => return Ok(done),
    };
    let title = |title: &str| Map::from_iter([("title".to_owned(), Value::from(title))]);
    let merge = merge(&title(&deck.title), title(&op.title), &title(&op.base_title));
    if !merge.changes.is_empty() {
        write::retitle(&cx.db, &deck.id, &op.title, At(cx.now)).await?;
    }
    Ok(Done::merged(op.op_id, merge))
}

async fn delete_deck(cx: &Cx, op: &DeckDelete) -> Result<Done> {
    if find_own(&cx.db, cx.user.id, &op.deck_id).await?.is_none() {
        // Deleted already, here or by another device: what was asked is so.
        let mine = buried(cx, "deck", &op.deck_id).await? == Some(cx.user.id);
        let not_found = || Done::rejected(op.op_id, "deck_not_found".into());
        return Ok(if mine { Done::is(op.op_id, "duplicate") } else { not_found() });
    }
    write::drop_deck(&cx.db, cx.user.id, &op.deck_id, At(cx.now)).await?;
    Ok(Done::is(op.op_id, "applied"))
}

async fn create_card(cx: &Cx, op: &CardCreate) -> Result<Done> {
    let deck = match my_deck(cx, op.op_id, &op.deck_id).await? {
        Ok(deck) => deck,
        Err(done) => return Ok(done),
    };
    if buried(cx, "word", &op.word_id.0).await?.is_some() {
        return Ok(Done::is(op.op_id, "gone"));
    }
    const SQL: &str = "SELECT w.owner_deck_id IS NOT DISTINCT FROM $2 AND EXISTS (
            SELECT 1 FROM deck_words WHERE deck_id = $2 AND word_id = $1) FROM words w WHERE w.id = $1";
    if let Some(row) = cx.db.opt(SQL, &[&op.word_id.0, &deck.id]).await? {
        let here: bool = row.try_get(0)?;
        return Ok(if here { Done::is(op.op_id, "duplicate") } else { Done::rejected(op.op_id, "id_taken".into()) });
    }
    let word = write::add_card(&cx.db, &deck, op.card.clone(), At(cx.now), Some(op.word_id.0.clone())).await?;
    // A course word is linked, not copied: the device learns which word the card is.
    Ok(Done { word_id: Some(word).filter(|word| *word != op.word_id.0), ..Done::is(op.op_id, "applied") })
}

async fn update_card(cx: &Cx, op: &CardUpdate) -> Result<Done> {
    let deck = match my_deck(cx, op.op_id, &op.deck_id).await? {
        Ok(deck) => deck,
        Err(done) => return Ok(done),
    };
    // Deleted, here or on another device: bringing it back is a new card.
    let Some(card) = write::find_card(&cx.db, &deck.id, &op.word_id).await? else {
        return Ok(Done::is(op.op_id, "gone"));
    };
    let mut current = Map::new();
    for (field, value) in [
        ("headword", &card.headword),
        ("pos", &card.pos),
        ("translation", &card.translation),
        ("example", &card.example),
        ("example_translation", &card.example_translation),
        ("language", &card.language),
    ] {
        current.insert(field.into(), value.as_str().into());
    }
    let merge = merge(&current, fields(&op.fields)?, &fields(&op.base)?);
    if !merge.changes.is_empty() {
        current.extend(merge.changes.clone());
        let whole = serde_json::from_value::<CardIn>(current.into());
        let whole = whole.map_err(|_| Error::invalid("invalid_request", "The card is not valid"))?;
        write::change_card(&cx.db, &deck, &card, &whole, At(cx.now)).await?;
    }
    Ok(Done::merged(op.op_id, merge))
}

async fn delete_card(cx: &Cx, op: &CardDelete) -> Result<Done> {
    let deck = match my_deck(cx, op.op_id, &op.deck_id).await? {
        Ok(deck) => deck,
        Err(done) => return Ok(done),
    };
    if write::find_card(&cx.db, &deck.id, &op.word_id).await?.is_none() {
        return Ok(Done::is(op.op_id, "duplicate"));
    }
    write::take_out(&cx.db, cx.user.id, &deck.id, &op.word_id, At(cx.now)).await?;
    Ok(Done::is(op.op_id, "applied"))
}

async fn settings(cx: &mut Cx, op: &Settings) -> Result<Done> {
    if op.fields.study_days_per_week.is_some() {
        return Err(Error::invalid("online_only", "The promise is changed online"));
    }
    let user = &cx.user;
    let current = fields(json!({
        "name": user.name,
        "ui_language": user.ui_language,
        "language": user.language,
        "daily_target_words": user.daily_target_words,
        "ramp_enabled": user.ramp_enabled,
        "notify_morning": user.notify_morning,
        "notify_afternoon": user.notify_afternoon,
        "notify_report": user.notify_report,
        "notify_deadline": user.notify_deadline,
    }))?;
    let merge = merge(&current, fields(&op.fields)?, &op.base);
    if !merge.changes.is_empty() {
        me::apply(cx, &serde_json::from_value(merge.changes.clone().into())?).await?;
    }
    Ok(Done::merged(op.op_id, merge))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn only_what_nobody_else_touched_is_changed() {
        let current = map(json!({"a": 1, "b": 2, "c": 3}));
        let merge = merge(&current, map(json!({"a": 9, "b": 9, "c": 3})), &map(json!({"a": 1, "b": 1, "c": 1})));
        assert_eq!(merge.changes, map(json!({"a": 9})));
        assert_eq!(merge.conflicts, map(json!({"b": {"mine": 9, "server": 2}})));
    }

    #[test]
    fn an_operation_is_read_by_its_kind_and_nothing_extra_is_let_in() {
        let op = json!({"kind": "deck.delete", "op_id": Uuid::nil(), "deck_id": "g-1"});
        assert_eq!(serde_json::from_value::<Op>(op.clone()).map(|op| op.kind()).ok(), Some("deck.delete"));
        let mut more = map(op);
        more.insert("force".into(), true.into());
        assert!(serde_json::from_value::<Op>(more.into()).is_err());
    }
}
