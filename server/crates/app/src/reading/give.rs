//! A reading given to a group: its text (a library article, or the giver's own), the words to
//! learn from it (a deck given with it), its questions (the giver's copy) and a deadline. Any
//! member may give one; its giver and the group's owner may take it back. What members answered is
//! theirs, the giver's and the owner's to read.

use super::answers::Answer;
use super::questions::{self, Of, QuestionIn, QuestionOut};
use crate::decks::write::{CardIn, NewCard, NewDeck, append, lock_owner, new_deck};
use crate::decks::{ReadingRef, write};
use crate::groups::{Mine, membership};
use crate::me::CardLanguage;
use crate::{bank, reading};
use axum::Json;
use axum::http::StatusCode;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use slovar_core::days;
use slovar_kit::input::Path;
use slovar_kit::{At, Body, Cx, Db, Error, Result, record, together};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const MOST_WORDS: usize = 50;

fn not_found() -> Error {
    Error::missing("assignment_not_found", "No such reading")
}

record! {
    /// A reading given to one of my groups.
    #[derive(Serialize)]
    pub struct Given {
        id: Uuid,
        group_id: Uuid,
        group_name: String,
        reading_ref: String,
        title: String,
        /// Where its owner filed it (ADR 0105): one of the library's topics, or a category of
        /// theirs by name. As it is now; neither for a library article or a text since deleted.
        topic: Option<String>,
        category: Option<String>,
        /// Its giver's name.
        given_by: Option<String>,
        mine: bool,
        can_take_back: bool,
        deck_id: Option<String>,
        words: i64,
        due_on: Option<Date>,
        given_at: At,
    }
}

#[derive(Serialize)]
pub struct GivenOut {
    #[serde(flatten)]
    given: Given,
    questions: Vec<QuestionOut>,
}

/// Those I can see, newest first, or the one asked for.
async fn seen(db: &Db, user: Uuid, only: Option<Uuid>) -> Result<Vec<GivenOut>> {
    const GIVEN: &str = "SELECT a.id, a.group_id, g.name AS group_name, a.reading_ref, a.title,
            r.topic, c.name AS category, u.name AS given_by,
            a.given_by IS NOT DISTINCT FROM $1 AS mine,
            (a.given_by IS NOT DISTINCT FROM $1 OR m.role = 'owner') AS can_take_back, a.deck_id,
            (SELECT count(*) FROM deck_words w WHERE w.deck_id = a.deck_id) AS words, a.due_on, a.given_at
        FROM reading_assignments a JOIN groups g ON g.id = a.group_id
        JOIN group_members m ON m.group_id = g.id AND m.user_id = $1 LEFT JOIN users u ON u.id = a.given_by
        LEFT JOIN readings r ON r.id = CASE WHEN a.reading_ref LIKE 'reading:%'
            THEN substr(a.reading_ref, 9)::uuid END
        LEFT JOIN reading_categories c ON c.id = r.category_id
        WHERE a.removed_at IS NULL AND ($2::uuid IS NULL OR a.id = $2) ORDER BY a.given_at DESC";
    const QUESTIONS: &str =
        "SELECT q.id, q.assignment_id, q.kind, q.text, q.options, q.answer, q.min_words, q.max_words
        FROM reading_questions q JOIN reading_assignments a ON a.id = q.assignment_id
        JOIN group_members m ON m.group_id = a.group_id AND m.user_id = $1
        WHERE a.removed_at IS NULL AND ($2::uuid IS NULL OR a.id = $2) ORDER BY q.position";
    let (given, asked) =
        together!(db.all::<Given>(GIVEN, &[&user, &only]), db.all::<questions::Row>(QUESTIONS, &[&user, &only]))?;
    let mut questions: HashMap<Uuid, Vec<QuestionOut>> = HashMap::new();
    for row in asked {
        questions.entry(row.assignment_id.unwrap_or_default()).or_default().push(row.into());
    }
    let whole = |given: Given| GivenOut { questions: questions.remove(&given.id).unwrap_or_default(), given };
    Ok(given.into_iter().map(whole).collect())
}

/// Not in its group, or taken back: as if it never was.
async fn one(cx: &Cx, id: Uuid) -> Result<GivenOut> {
    seen(&cx.db, cx.user.id, Some(id)).await?.pop().ok_or_else(not_found)
}

pub(super) async fn mine(cx: Cx) -> Result<Json<Vec<GivenOut>>> {
    seen(&cx.db, cx.user.id, None).await.map(Json)
}

pub(super) async fn show(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<GivenOut>> {
    one(&cx, id).await.map(Json)
}

// --- giving ---

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Giving {
    group_id: Uuid,
    reading_ref: ReadingRef,
    #[serde(default)]
    words: Vec<CardIn>,
    #[serde(default)]
    questions: Vec<QuestionIn>,
    due_on: Option<Date>,
}

/// The text's title and the language of its meanings, if I may give it.
async fn text(cx: &Cx, reference: &str) -> Result<(String, CardLanguage)> {
    if let Some(article) = bank::LIBRARY.get(reference) {
        return Ok((article.title.clone(), CardLanguage::Ru));
    }
    let id = reference.strip_prefix("reading:").and_then(|id| Uuid::parse_str(id).ok());
    let id = id.ok_or_else(reading::not_found)?;
    const SQL: &str = "SELECT title, language FROM readings WHERE id = $1 AND owner_id = $2";
    let row = cx.db.opt(SQL, &[&id, &cx.user.id]).await?.ok_or_else(reading::not_found)?;
    Ok((row.try_get(0)?, CardLanguage::of(Some(row.try_get(1)?))))
}

/// Gives a reading; the caller has begun and commits. Returns the giving's id.
async fn hand(cx: &Cx, group: &Mine, title: &str, language: CardLanguage, giving: Giving) -> Result<Uuid> {
    let today = days::local_date(cx.now, &days::zone(&group.time_zone).unwrap_or(jiff::tz::TimeZone::UTC));
    if giving.due_on.is_some_and(|due_on| due_on < today) {
        return Err(Error::invalid("due_in_past", "Pick today or a later day"));
    }
    let (db, id, now) = (&cx.db, Uuid::new_v4(), At(cx.now));
    const GIVE: &str = "INSERT INTO reading_assignments (id, group_id, reading_ref, title, given_by, due_on, given_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7)";
    db.run(GIVE, &[&id, &group.id, &giving.reading_ref.0, &title, &cx.user.id, &giving.due_on, &now]).await?;
    questions::replace(db, Of::Giving(id), &giving.questions).await?;
    if giving.words.is_empty() {
        return Ok(id);
    }
    // A deck of the giver's, learned as any group deck; it names this reading.
    lock_owner(db, cx.user.id).await?;
    let language = giving.words.iter().find_map(|word| word.language).unwrap_or(language);
    let short: String = title.chars().take(80).collect();
    let made_from = format!("assignment:{id}");
    let deck = NewDeck { id: None, title: &short, language: Some(language), reading_ref: Some(&made_from) };
    let deck_id = new_deck(db, &cx.user, deck, now).await?;
    let mut named = HashSet::new();
    let cards = giving.words.into_iter().map(NewCard::from).filter(|card| named.insert(card.headword.clone()));
    append(db, &deck_id, language.code(), &cards.collect::<Vec<_>>(), now).await?;
    const PUBLISH: &str = "WITH published AS (UPDATE decks SET status = 'published' WHERE id = $3),
            named AS (UPDATE reading_assignments SET deck_id = $3 WHERE id = $1)
        INSERT INTO deck_assignments (id, group_id, deck_id, assigned_by, assigned_at, due_on)
        VALUES ($4, $2, $3, $5, $6, $7)";
    let params: [slovar_kit::db::Param<'_>; 7] =
        [&id, &group.id, &deck_id, &Uuid::new_v4(), &cx.user.id, &now, &giving.due_on];
    db.run(PUBLISH, &params).await?;
    write::mark(db, &deck_id, now).await?;
    Ok(id)
}

pub(super) async fn give(cx: Cx, Body(body): Body<Giving>) -> Result<(StatusCode, Json<GivenOut>)> {
    questions::few(&body.questions)?;
    if body.words.len() > MOST_WORDS {
        return Err(Error::invalid("invalid_request", "Invalid fields: words"));
    }
    let (group, (title, language)) =
        together!(membership(&cx.db, &cx.user, body.group_id), text(&cx, &body.reading_ref.0))?;
    cx.db.begin();
    let id = hand(&cx, &group, &title, language, body).await?;
    cx.db.commit().await?;
    Ok((StatusCode::CREATED, Json(one(&cx, id).await?)))
}

/// For a group's task that links a reading: given to the group unless it has it. The caller
/// commits. Returns its title.
pub async fn for_task(cx: &Cx, group_id: Uuid, reference: &str) -> Result<String> {
    const SQL: &str =
        "SELECT title FROM reading_assignments WHERE group_id = $1 AND reading_ref = $2 AND removed_at IS NULL LIMIT 1";
    if let Some(row) = cx.db.opt(SQL, &[&group_id, &reference]).await? {
        return Ok(row.try_get(0)?);
    }
    let reading_ref = ReadingRef::try_from(reference.to_owned()).map_err(|_| reading::not_found())?;
    let (group, (title, language)) = together!(membership(&cx.db, &cx.user, group_id), text(cx, reference))?;
    let giving = Giving { group_id, reading_ref, words: Vec::new(), questions: Vec::new(), due_on: None };
    hand(cx, &group, &title, language, giving).await?;
    Ok(title)
}

/// No longer the group's. Its words' deck goes with it; what was learned and answered stays.
pub(super) async fn take_back(cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    let GivenOut { given, .. } = one(&cx, id).await?;
    if !given.can_take_back {
        return Err(Error::new(403, "not_allowed", "Only its giver or the group's owner can take it back"));
    }
    const SQL: &str = "WITH deck AS (
            UPDATE deck_assignments SET removed_at = $4 WHERE group_id = $2 AND deck_id = $3 AND removed_at IS NULL
        ) UPDATE reading_assignments SET removed_at = $4 WHERE id = $1";
    cx.db.run(SQL, &[&id, &given.group_id, &given.deck_id, &At(cx.now)]).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- what the group answered ---

#[derive(Serialize)]
pub(super) struct Answers {
    questions: usize,
    choice_questions: usize,
    words: i64,
    /// Whether I see what each member answered.
    may_see: bool,
    members: Vec<Member>,
}

#[derive(Serialize)]
struct Member {
    name: Option<String>,
    me: bool,
    answered: usize,
    correct: Option<usize>,
    words_met: Option<i64>,
    answers: Vec<Answer>,
}

/// What each member answered, for its giver and the group's owner; for everyone else, who answered
/// how many. Me first, then by name: never ranked.
pub(super) async fn answers(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Answers>> {
    const MEMBERS: &str = "SELECT u.id, u.name, (SELECT count(*) FROM user_word_progress p
                JOIN deck_words w ON w.word_id = p.word_id AND w.deck_id = a.deck_id WHERE p.user_id = u.id) AS met
        FROM reading_assignments a JOIN group_members m ON m.group_id = a.group_id JOIN users u ON u.id = m.user_id
        WHERE a.id = $1";
    const ANSWERS: &str = "SELECT x.user_id, x.question_ref, x.question_text, x.text, x.words, x.sent_at, x.updated_at,
            x.choice, x.correct
        FROM reading_answers x JOIN reading_assignments a ON a.id = $1
        JOIN group_members m ON m.group_id = a.group_id AND m.user_id = x.user_id
        WHERE x.reading_ref = 'assignment:' || a.id";
    let (GivenOut { given, questions }, members, rows) =
        together!(one(&cx, id), cx.db.rows(MEMBERS, &[&id]), cx.db.rows(ANSWERS, &[&id]))?;
    let may_see = given.can_take_back;
    let mut by_member: HashMap<Uuid, Vec<Answer>> = HashMap::new();
    for row in &rows {
        by_member.entry(row.try_get("user_id")?).or_default().push(slovar_kit::db::Record::read(row)?);
    }
    let place = |answer: &Answer| questions.iter().position(|q| q.id == answer.question_ref).unwrap_or(usize::MAX);
    let member = |row: &slovar_kit::db::Row| -> Result<Member> {
        let user: Uuid = row.try_get("id")?;
        let mut answers = by_member.remove(&user).unwrap_or_default();
        answers.sort_by_key(place);
        Ok(Member {
            name: row.try_get("name")?,
            me: user == cx.user.id,
            answered: answers.len(),
            correct: may_see.then(|| answers.iter().filter(|answer| answer.correct == Some(true)).count()),
            words_met: if may_see && given.deck_id.is_some() { Some(row.try_get("met")?) } else { None },
            answers: if may_see { answers } else { Vec::new() },
        })
    };
    let mut members = members.iter().map(member).collect::<Result<Vec<_>>>()?;
    members.sort_by_cached_key(|member| (!member.me, member.name.as_deref().unwrap_or("").to_lowercase()));
    Ok(Json(Answers {
        questions: questions.len(),
        choice_questions: questions.iter().filter(|question| question.kind == "choice").count(),
        words: given.words,
        may_see,
        members,
    }))
}
