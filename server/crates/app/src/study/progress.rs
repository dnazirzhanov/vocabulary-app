//! What the learner knows and how steadily they study: home's course, «Мои колоды», a deck's page
//! and «Прогресс» (ADR 0015, 0019, 0020, 0022, 0027). All of it is read, in one trip.

use super::pace::recall;
use super::shelf::{Given, Row, Shelf, course_open, studied};
use super::spelling::{self, Standing};
use crate::promise;
use axum::routing::get;
use axum::{Json, Router};
use jiff::civil::Date;
use serde::Serialize;
use slovar_core::days;
use slovar_core::promise::Studied;
use slovar_kit::input::Path;
use slovar_kit::{App, At, Cx, Result, record, together};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/decks", get(course))
        .route("/api/decks/library", get(library))
        .route("/api/decks/{deck_id}/stats", get(deck_page))
        .route("/api/progress", get(overall))
        .route("/api/progress/decks", get(by_deck))
}

async fn shelf(cx: &Cx) -> Result<Shelf> {
    Shelf::load(&cx.db, &cx.settings, &cx.user, cx.now, &cx.zone).await
}

// --- home ---

#[derive(Serialize)]
struct Level {
    id: String,
    title: String,
    description: String,
    level: Option<String>,
    level_order: i32,
    locked: bool,
    course_goal: Option<Goal>,
    word_count: i64,
    introduced_count: i64,
    due_count: i64,
    learning_count: i64,
    review_count: i64,
    new_today: i64,
    next_due_at: Option<At>,
}

#[derive(Serialize)]
struct Goal {
    target_words: i32,
    coverage_percent: i32,
}

/// The course's levels. The current one offers today's new words; so does one given to my group.
async fn course(cx: Cx) -> Result<Json<Vec<Level>>> {
    let shelf = shelf(&cx).await?;
    let Some(current) = shelf.current_level() else { return Ok(Json(Vec::new())) };
    let allowance = shelf.plan(current).allowance();
    let level = |deck: &Row| Level {
        locked: shelf.locked(deck),
        new_today: if deck.id == current.id || shelf.given(&deck.id).is_some() {
            allowance.min(deck.left())
        } else {
            0
        },
        course_goal: (deck.goal_words.filter(|n| *n > 0))
            .zip(deck.goal_coverage_percent.filter(|n| *n > 0))
            .map(|(target_words, coverage_percent)| Goal { target_words, coverage_percent }),
        id: deck.id.clone(),
        title: deck.title.clone(),
        description: deck.description.clone(),
        level: deck.level.clone(),
        level_order: deck.level_order,
        word_count: deck.words,
        introduced_count: deck.met,
        due_count: deck.due,
        learning_count: deck.learning,
        review_count: deck.due - deck.learning,
        next_due_at: deck.next_due_at,
    };
    Ok(Json(shelf.levels().map(level).collect()))
}

// --- «Мои колоды» ---

#[derive(Clone, Serialize)]
pub struct AssignedGroup {
    pub id: Uuid,
    pub name: String,
    pub due_on: Option<Date>,
}

#[derive(Serialize)]
struct LibraryDeck {
    id: String,
    title: String,
    word_count: i64,
    introduced_count: i64,
    learning_count: i64,
    review_count: i64,
    new_today: i64,
    next_due_at: Option<At>,
    due_on: Option<Date>,
    groups: Vec<AssignedGroup>,
    group_name: Option<String>,
    author: Option<String>,
    reading_ref: Option<String>,
}

#[derive(Serialize)]
struct Library {
    mine: Vec<LibraryDeck>,
    from_groups: Vec<LibraryDeck>,
}

/// Decks I wrote, newest first, and decks others gave my groups.
async fn library(cx: Cx) -> Result<Json<Library>> {
    const SHARED: &str = "SELECT a.deck_id, g.id, g.name, a.due_on FROM decks d
        JOIN deck_assignments a ON a.deck_id = d.id AND a.removed_at IS NULL JOIN groups g ON g.id = a.group_id
        WHERE d.owner_id = $1 ORDER BY a.assigned_at";
    let (shelf, rows) = together!(shelf(&cx), cx.db.rows(SHARED, &[&cx.user.id]))?;
    let mut shared: HashMap<String, Vec<AssignedGroup>> = HashMap::new();
    for row in &rows {
        let group = AssignedGroup { id: row.try_get(1)?, name: row.try_get(2)?, due_on: row.try_get(3)? };
        shared.entry(row.try_get(0)?).or_default().push(group);
    }
    let out = |deck: &Row, given: Option<&Given>| LibraryDeck {
        id: deck.id.clone(),
        title: deck.title.clone(),
        word_count: deck.words,
        introduced_count: deck.met,
        learning_count: deck.learning,
        review_count: deck.due - deck.learning,
        new_today: shelf.new_today(deck),
        next_due_at: deck.next_due_at,
        due_on: given.and_then(|given| given.due_on),
        groups: shared.get(&deck.id).cloned().unwrap_or_default(),
        group_name: given.map(|given| given.group_name.clone()),
        author: given.and_then(|given| given.author.clone()),
        reading_ref: deck.reading_ref.clone(),
    };
    let is_mine = |deck: &&Row| deck.owner_id == Some(cx.user.id);
    let mut mine: Vec<&Row> = shelf.decks.iter().filter(is_mine).collect();
    mine.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));
    let given = shelf.given.iter().filter_map(|given| Some((shelf.deck(&given.deck_id).ok()?, given)));
    Ok(Json(Library {
        mine: mine.into_iter().map(|deck| out(deck, None)).collect(),
        from_groups: given.filter(|(deck, _)| !is_mine(deck)).map(|(deck, given)| out(deck, Some(given))).collect(),
    }))
}

// --- a deck's page ---

#[derive(Serialize)]
struct DeckPage {
    id: String,
    title: String,
    kind: &'static str,
    level: Option<String>,
    is_mine: bool,
    author: Option<String>,
    group_name: Option<String>,
    word_count: i64,
    introduced_count: i64,
    learning_count: i64,
    review_count: i64,
    well_learned: i64,
    learned: i64,
    new_today: i64,
    next_due_at: Option<At>,
    locked: bool,
    spelling_today: Standing,
}

async fn deck_page(cx: Cx, Path(deck_id): Path<String>) -> Result<Json<DeckPage>> {
    let (shelf, spelling_today) =
        together!(shelf(&cx), spelling::standing(&cx.db, &cx.user, &deck_id, cx.now, &cx.zone, None))?;
    let deck = shelf.deck(&deck_id)?;
    let given = shelf.given(&deck.id);
    let locked = shelf.locked(deck);
    Ok(Json(DeckPage {
        kind: kind(deck),
        is_mine: deck.owner_id == Some(cx.user.id),
        author: given.and_then(|given| given.author.clone()),
        group_name: given.map(|given| given.group_name.clone()),
        word_count: deck.words,
        introduced_count: deck.met,
        learning_count: deck.learning,
        review_count: deck.due - deck.learning,
        well_learned: deck.known,
        learned: deck.learned,
        new_today: if locked { 0 } else { shelf.new_today(deck) },
        next_due_at: deck.next_due_at,
        locked,
        spelling_today,
        id: deck.id.clone(),
        title: deck.title.clone(),
        level: deck.level.clone(),
    }))
}

fn kind(deck: &Row) -> &'static str {
    if deck.is_course() { "course" } else { "user" }
}

// --- «Прогресс», deck by deck ---

#[derive(Serialize)]
struct DeckProgress {
    id: String,
    title: String,
    kind: &'static str,
    level: Option<String>,
    is_mine: bool,
    author: Option<String>,
    group_name: Option<String>,
    word_count: i64,
    met: i64,
    learned: i64,
    known: i64,
    last_studied_at: Option<At>,
    new_today: i64,
    goal_today: i64,
    due_on: Option<Date>,
    pace: i64,
}

#[derive(Serialize)]
struct Knowledge {
    decks: Vec<DeckProgress>,
    #[serde(flatten)]
    totals: Totals,
}

record! {
    /// Over distinct words: one in two decks counts once.
    #[derive(Default, Serialize)]
    struct Totals {
        met: i64,
        learned: i64,
        known: i64,
        /// First recalled since Monday.
        learned_this_week: i64,
    }
}

/// Decks studied in themselves: a lesson or hard words in them with an answer (a finished one had
/// some, even once they are gone, ADR 0044). A word met in another deck doesn't start this one.
macro_rules! started {
    () => {
        concat!(
            "SELECT d.id FROM decks d WHERE ",
            studied!(),
            " AND EXISTS (SELECT 1 FROM learning_sessions s
                WHERE s.user_id = $1 AND s.deck_id = d.id AND s.kind <> 'spelling' AND (s.completed_at IS NOT NULL
                    OR EXISTS (SELECT 1 FROM review_attempts r WHERE r.session_id = s.id)))"
        )
    };
}

/// What I know, in the decks I've started. «Learned» is evidence of memory, not exposure: a word
/// recalled in a later review.
async fn by_deck(cx: Cx) -> Result<Json<Knowledge>> {
    const TOTALS: &str = concat!(
        "SELECT count(*) AS met, count(p.first_recalled_at) AS learned,
            count(*) FILTER (WHERE p.fsrs_state = 2 AND p.stability >= 21) AS known,
            count(*) FILTER (WHERE p.first_recalled_at >= $3) AS learned_this_week
        FROM user_word_progress p WHERE p.user_id = $1
            AND p.word_id IN (SELECT w.word_id FROM deck_words w WHERE w.deck_id IN (",
        started!(),
        "))"
    );
    let open = course_open(&cx.settings, &cx.user);
    let monday = At(days::midnight(days::week_of(cx.today())[0], &cx.zone));
    let (shelf, started, totals) = together!(
        shelf(&cx),
        cx.db.column::<String>(started!(), &[&cx.user.id, &open]),
        cx.db.first::<Totals>(TOTALS, &[&cx.user.id, &open, &monday]),
    )?;
    let started: HashSet<String> = started.into_iter().collect();
    // Levels share the course's pace, so only the one the learner is on carries today's goal.
    let current = shelf.levels().find(|deck| deck.left() > 0).map(|deck| &deck.id);
    let mut decks: Vec<DeckProgress> = (shelf.decks.iter())
        .filter(|deck| deck.words > 0 && started.contains(&deck.id))
        .map(|deck| {
            let given = shelf.given(&deck.id);
            let today = shelf.plan(deck);
            let paced = !deck.is_course() || Some(&deck.id) == current;
            let shown = |value: i64| if paced { value } else { 0 };
            DeckProgress {
                id: deck.id.clone(),
                title: deck.title.clone(),
                kind: kind(deck),
                level: deck.level.clone(),
                is_mine: deck.owner_id == Some(cx.user.id),
                author: given.and_then(|given| given.author.clone()),
                group_name: given.map(|given| given.group_name.clone()),
                word_count: deck.words,
                met: deck.met,
                learned: deck.learned,
                known: deck.known,
                last_studied_at: deck.last_seen_at,
                new_today: shown(today.new_today),
                goal_today: shown(today.goal.min(today.new_today + deck.left())),
                due_on: given.and_then(|given| given.due_on),
                pace: shown(today.target),
            }
        })
        .collect();
    decks.sort_by_key(|deck| Reverse(deck.last_studied_at));
    Ok(Json(Knowledge { decks, totals: totals.unwrap_or_default() }))
}

// --- the whole course ---

record! {
    #[derive(Serialize)]
    struct Stages { introduced: i64, reviewing: i64, well_learned: i64, due: i64 }
}

#[derive(Serialize)]
struct DayOut {
    date: Date,
    active: bool,
    studied: bool,
    cards: i64,
}

#[derive(Serialize)]
struct RecallRate {
    recalled: i64,
    reviewed: i64,
    days: i64,
}

#[derive(Serialize)]
struct Overall {
    words: Option<Stages>,
    today: DayOut,
    streak_weeks: usize,
    activity: Vec<DayOut>,
    promised_week: [bool; 7],
    recall: RecallRate,
}

async fn overall(cx: Cx) -> Result<Json<Overall>> {
    // Every published level of the course; decks people wrote never count toward its goal.
    const STAGES: &str = "SELECT count(*) AS introduced, count(*) FILTER (WHERE NOT well) AS reviewing,
            count(*) FILTER (WHERE well) AS well_learned, count(*) FILTER (WHERE due_at <= $2) AS due
        FROM (SELECT p.due_at, p.fsrs_state = 2 AND coalesce(p.stability, 0) >= 21 AS well FROM user_word_progress p
            WHERE p.user_id = $1 AND EXISTS (SELECT 1 FROM deck_words w JOIN decks d ON d.id = w.deck_id
                WHERE w.word_id = p.word_id AND d.kind = 'course' AND d.status = 'published')) mine";
    let today = cx.today();
    let since = days::midnight(days::plus(today, -promise::HISTORY_DAYS), &cx.zone);
    let (now, me) = (At(cx.now), [cx.user.id]);
    let (words, mut studied, promise, recall) = together!(
        cx.db.first::<Stages>(STAGES, &[&cx.user.id, &now]),
        promise::days(&cx.db, &me, since, Some(&cx.zone)),
        promise::of(&cx.db, &cx.user),
        recall(&cx),
    )?;
    let studied = studied.remove(&cx.user.id).unwrap_or_default();
    let day =
        |date: Date, active: bool, day: Studied| DayOut { date, active, studied: day.finished, cards: day.answers };
    Ok(Json(Overall {
        words,
        today: day(today, studied.contains_key(&today), studied.get(&today).copied().unwrap_or_default()),
        streak_weeks: promise.week_streak(&studied, today),
        activity: studied.iter().map(|(date, studied)| day(*date, true, *studied)).collect(),
        promised_week: promise.promised_week(today),
        recall: RecallRate { recalled: recall.recalled, reviewed: recall.reviewed, days: 30 },
    }))
}
