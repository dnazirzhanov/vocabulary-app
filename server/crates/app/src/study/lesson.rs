//! Lessons: start, resume, answer, hint, finish (ADR 0012, 0016, 0035, 0050).

use super::answer::{self, Known, Lesson, Response, known_columns};
use super::shelf::{Shelf, visible, words_left};
use super::spelling::{self, Standing, met_since};
use super::words::{Word, card_columns, card_of, word_columns};
use crate::me;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use slovar_core::fsrs::{self, Card};
use slovar_core::ladder::Mode;
use slovar_core::lesson::{HARD_CARDS, REVIEW_CARDS, Step, plan_cards, plan_spelling};
use slovar_core::spelling as letters;
use slovar_kit::db::Record;
use slovar_kit::input::{Int, Path, Text};
use slovar_kit::limits::{Limit, MINUTE};
use slovar_kit::{App, At, Body, Cx, Error, Result, record, together};
use std::collections::{HashMap, HashSet};
use tokio::join;
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/sessions", post(start))
        .route("/api/sessions/active", get(active))
        .route("/api/sessions/{id}", get(show))
        .route("/api/sessions/{id}/attempts", post(answer))
        .route("/api/sessions/{id}/exercises/{exercise}/hint", post(hint))
        .route("/api/sessions/{id}/complete", post(complete))
}

const ANSWERS: Limit = Limit {
    name: "attempts",
    window: MINUTE,
    code: "rate_limited",
    message: "Too many answers at once; wait a moment",
};

record! {
    pub struct Session {
        pub id: Uuid,
        pub kind: String,
        pub deck_id: Option<String>,
        pub plan: Jsonb<Vec<Step>>,
        pub completed_at: Option<At>,
    }
}

record! {
    pub struct Attempt {
        pub exercise_id: String,
        pub word_id: String,
        pub exercise_type: String,
        pub correct: Option<bool>,
        pub rating: Option<i16>,
        pub was_review: bool,
        pub due_after: Option<At>,
    }
}

// --- what is sent ---

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Exercise {
    Card {
        id: String,
        word: Word,
        new: bool,
        previews: Vec<Preview>,
    },
    /// The meaning, never the word: it comes along only to be heard when asked for (ADR 0047).
    Spelling {
        id: String,
        prompt: Prompt,
        slots: usize,
        separators: Vec<Separator>,
        tiles: Vec<String>,
        hint: Option<Hint>,
        pronunciation: Pronunciation,
    },
}

/// When the card comes back if given this rating.
#[derive(Serialize)]
struct Preview {
    rating: usize,
    seconds: i64,
}

#[derive(Serialize)]
pub struct Prompt {
    pub translation: String,
    pub pos: String,
}

/// A phrase's fixed gap: the slots before it, and the character.
#[derive(Serialize)]
pub struct Separator {
    after: usize,
    char: char,
}

pub fn separators(headword: &str) -> Vec<Separator> {
    letters::separators(headword).into_iter().map(|(after, char)| Separator { after, char }).collect()
}

#[derive(Serialize)]
struct Pronunciation {
    key: String,
    text: String,
}

#[derive(Serialize)]
struct Hint {
    position: usize,
    letter: char,
}

#[derive(Serialize)]
struct Inserted {
    index: usize,
    exercise: Exercise,
}

#[derive(Serialize)]
struct Outcome {
    exercise_id: String,
    rating: Option<i16>,
    next_due_at: Option<At>,
    correct: Option<bool>,
    /// The word itself, shown only once answered.
    answer: Option<String>,
    inserted: Vec<Inserted>,
}

impl Outcome {
    fn of(attempt: &Attempt, headword: &str) -> Self {
        let card = attempt.exercise_type == "card";
        Self {
            exercise_id: attempt.exercise_id.clone(),
            rating: attempt.rating,
            next_due_at: attempt.due_after.filter(|_| card),
            correct: attempt.correct,
            answer: (!card).then(|| headword.to_owned()),
            inserted: Vec::new(),
        }
    }
}

#[derive(Serialize)]
struct SessionOut {
    id: Uuid,
    kind: String,
    deck_id: Option<String>,
    completed: bool,
    exercises: Vec<Exercise>,
    results: Vec<Outcome>,
}

fn exercise(cx: &Cx, step: &Step, word: &Word, card: Option<&Card>) -> Exercise {
    if step.is_spelling() {
        let spelled = letters::letters(&word.headword);
        return Exercise::Spelling {
            id: step.id.clone(),
            prompt: Prompt { translation: word.translation.clone(), pos: word.pos.clone() },
            slots: spelled.len(),
            separators: separators(&word.headword),
            tiles: step.tiles.clone().unwrap_or_default(),
            hint: step.hint.and_then(|position| hinted(&spelled, position)),
            pronunciation: Pronunciation { key: word.id.clone(), text: word.headword.clone() },
        };
    }
    let previews = fsrs::previews(card, cx.now, &cx.user.zone());
    let previews = previews.into_iter().enumerate().map(|(n, seconds)| Preview { rating: n + 1, seconds }).collect();
    Exercise::Card { id: step.id.clone(), word: word.clone(), new: step.new, previews }
}

fn hinted(letters: &str, position: usize) -> Option<Hint> {
    letters.chars().nth(position).map(|letter| Hint { position, letter })
}

type Cards = HashMap<String, (Word, Option<Card>)>;

async fn cards<'a>(cx: &Cx, words: impl IntoIterator<Item = &'a String>) -> Result<Cards> {
    const SQL: &str = concat!(
        "SELECT ",
        word_columns!(),
        ", ",
        card_columns!(),
        "
        FROM words w LEFT JOIN user_word_progress p ON p.word_id = w.id AND p.user_id = $1 WHERE w.id = ANY($2)"
    );
    let ids: Vec<&String> = words.into_iter().collect::<HashSet<_>>().into_iter().collect();
    let rows = cx.db.rows(SQL, &[&cx.user.id, &ids]).await?;
    rows.iter().map(|row| Word::read(row).and_then(|word| Ok((word.id.clone(), (word, card_of(row)?))))).collect()
}

async fn attempts(cx: &Cx, session: Uuid) -> Result<HashMap<String, Attempt>> {
    const SQL: &str = "SELECT exercise_id, word_id, exercise_type, correct, rating, was_review, due_after
        FROM review_attempts WHERE session_id = $1";
    let found = cx.db.all::<Attempt>(SQL, &[&session]).await?;
    Ok(found.into_iter().map(|attempt| (attempt.exercise_id.clone(), attempt)).collect())
}

async fn present(cx: &Cx, session: Session) -> Result<SessionOut> {
    let words = session.plan.0.iter().map(|step| &step.word_id);
    let (cards, attempts) = together!(cards(cx, words), attempts(cx, session.id))?;
    Ok(presented(cx, session, &cards, &attempts))
}

fn presented(cx: &Cx, session: Session, cards: &Cards, attempts: &HashMap<String, Attempt>) -> SessionOut {
    let known = || session.plan.0.iter().filter_map(|step| Some((step, cards.get(&step.word_id)?)));
    SessionOut {
        exercises: known().map(|(step, (word, card))| exercise(cx, step, word, card.as_ref())).collect(),
        results: known()
            .filter_map(|(step, (word, _))| Some(Outcome::of(attempts.get(&step.id)?, &word.headword)))
            .collect(),
        id: session.id,
        kind: session.kind,
        deck_id: session.deck_id,
        completed: session.completed_at.is_some(),
    }
}

// --- resuming ---

/// Someone else's lesson looks like a missing one; so does one planned on a device, whose answers
/// come only through sync (ADR 0062).
async fn owned(cx: &Cx, id: Uuid) -> Result<Session> {
    const SQL: &str = "SELECT id, kind, deck_id, plan, completed_at FROM learning_sessions
        WHERE id = $1 AND user_id = $2 AND origin = 'server'";
    let found = cx.db.first(SQL, &[&id, &cx.user.id]).await?;
    found.ok_or_else(|| Error::missing("session_not_found", "Session not found"))
}

record! {
    struct Stale { stale: bool }
}

/// The unfinished lesson, or the unfinished spelling: one of each may be open, so a paused
/// spelling never blocks a lesson (ADR 0026). With it, whether new words were met since.
async fn open(cx: &Cx, spelling: bool) -> Result<Option<(Session, bool)>> {
    const SQL: &str = concat!(
        "SELECT s.id, s.kind, s.deck_id, s.plan, s.completed_at, ",
        met_since!(),
        " AS stale
        FROM learning_sessions s WHERE s.user_id = $1 AND s.origin = 'server' AND s.completed_at IS NULL
            AND s.set_aside_at IS NULL AND (s.kind = 'spelling') = $2"
    );
    let row = cx.db.opt(SQL, &[&cx.user.id, &spelling]).await?;
    row.as_ref().map(|row| Ok((Session::read(row)?, Stale::read(row)?.stale))).transpose()
}

#[derive(Serialize)]
struct Active {
    session: Option<SessionOut>,
}

async fn active(cx: Cx) -> Result<Json<Active>> {
    let session = match open(&cx, false).await? {
        Some((session, _)) => Some(present(&cx, session).await?),
        None => None,
    };
    Ok(Json(Active { session }))
}

async fn show(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<SessionOut>> {
    let session = owned(&cx, id).await?;
    present(&cx, session).await.map(Json)
}

// --- starting ---

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Start {
    Study(Study),
    Hard(Hard),
    Spelling(Spelling),
}

/// One deck: its due cards, then its new words. No deck: every deck's due cards, then the current
/// level's new words.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Study {
    #[serde(default)]
    deck_id: Option<Text<0, 64>>,
}

/// The learner's hardest words of a deck; the schedule stands still.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hard {
    deck_id: Text<0, 64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spelling {
    deck_id: Text<0, 64>,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    size: Size,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(try_from = "i64")]
struct Size(usize);

impl Default for Size {
    fn default() -> Self {
        Self(slovar_core::ladder::DEFAULT_SIZE)
    }
}

impl TryFrom<i64> for Size {
    type Error = &'static str;
    fn try_from(size: i64) -> Result<Self, &'static str> {
        if matches!(size, 5 | 10 | 20 | 30) { Ok(Self(size as usize)) } else { Err("5, 10, 20 or 30") }
    }
}

/// A lesson worked out and not yet stored.
#[derive(Default)]
struct Planned {
    kind: &'static str,
    deck_id: String,
    plan: Vec<Step>,
    /// The day's plan and the promise, as a study lesson records them (ADR 0015).
    day_target: Option<i16>,
    promised_days: Option<i16>,
    /// How many of a spelling's words are today's new ones.
    spelling_words: Option<i16>,
}

/// Starts a lesson, or returns the unfinished one of its kind. One open in another deck is set
/// aside: the learner chose this deck now, and its answers are kept (ADR 0035).
async fn start(mut cx: Cx, Body(request): Body<Start>) -> Result<Json<SessionOut>> {
    me::remember_zone(&mut cx).await?;
    let cx = cx;
    match request {
        Start::Study(study) => {
            let deck_id = study.deck_id.as_deref();
            // Asked before the plan is known to be wanted: it costs no more than waiting to know.
            let (open, plan) = join!(open(&cx, false), plan_study(&cx, deck_id));
            let open = open?;
            match open {
                Some((open, _)) if deck_id.is_none() || open.deck_id.as_deref() == deck_id => {
                    present(&cx, open).await.map(Json)
                }
                open => begin(&cx, open.map(|(open, _)| open.id), plan?).await,
            }
        }
        Start::Hard(hard) => {
            let deck_id = Some(&*hard.deck_id);
            let (open, plan) = join!(open(&cx, false), plan_hard(&cx, &hard.deck_id));
            match open? {
                Some((open, _)) if open.deck_id.as_deref() == deck_id => present(&cx, open).await.map(Json),
                open => begin(&cx, open.map(|(open, _)| open.id), plan?).await,
            }
        }
        Start::Spelling(spelling) => {
            // Only the main button, in its own deck, resumes a spelling (ADR 0050, 0056), and not
            // once new words were met since it was left (ADR 0064).
            let resumes = |open: &Session, stale: bool| {
                spelling.mode == Mode::Mix && open.deck_id.as_deref() == Some(&*spelling.deck_id) && !stale
            };
            match open(&cx, true).await? {
                Some((open, stale)) if resumes(&open, stale) => present(&cx, open).await.map(Json),
                open => {
                    let plan = plan_to_spell(&cx, &spelling).await?;
                    begin(&cx, open.map(|(open, _)| open.id), plan).await
                }
            }
        }
    }
}

async fn plan_study(cx: &Cx, deck_id: Option<&str>) -> Result<Planned> {
    const DUE: &str = "SELECT p.word_id FROM user_word_progress p
        WHERE p.user_id = $1 AND p.due_at <= $2
            AND ($3::text IS NULL OR EXISTS (SELECT 1 FROM deck_words w WHERE w.deck_id = $3 AND w.word_id = p.word_id))
        ORDER BY p.due_at, p.word_id LIMIT $4";
    let now = At(cx.now);
    let (shelf, left, due, new) = together!(
        Shelf::load(&cx.db, &cx.settings, &cx.user, cx.now, &cx.zone),
        words_left(&cx.db, &cx.settings, &cx.user),
        cx.db.column::<String>(DUE, &[&cx.user.id, &now, &deck_id, &REVIEW_CARDS]),
        async {
            match deck_id {
                Some(deck_id) => next_words(cx, deck_id).await,
                None => Ok(Vec::new()),
            }
        },
    )?;
    let (deck, new) = match deck_id {
        Some(id) => {
            let deck = shelf.deck(id)?;
            if shelf.locked(deck) {
                return Err(Error::conflict("deck_locked", "Finish the previous level first"));
            }
            (deck, new)
        }
        None => {
            let none = || Error::missing("deck_not_found", "No decks are published");
            let deck = shelf.current_level().ok_or_else(none)?;
            (deck, next_words(cx, &deck.id).await?)
        }
    };
    let today = shelf.plan(deck);
    let size = if today.blocked_by_reviews { 0 } else { today.next_lesson_size as usize };
    let new = &new[..new.len().min(size)];
    if due.is_empty() && new.is_empty() {
        return Err(if today.blocked_by_reviews {
            Error::conflict("reviews_first", "Too many reviews are due: review first")
        } else {
            Error::conflict("nothing_to_study", "Nothing is due and no new words are left")
        });
    }
    Ok(Planned {
        kind: "study",
        deck_id: deck.id.clone(),
        plan: plan_cards(&due, new),
        day_target: Some(today.recorded_target(left) as i16),
        promised_days: Some(cx.user.study_days_per_week),
        spelling_words: None,
    })
}

/// The deck's next words not met yet: as many as any lesson takes.
async fn next_words(cx: &Cx, deck_id: &str) -> Result<Vec<String>> {
    const SQL: &str = "SELECT w.word_id FROM deck_words w WHERE w.deck_id = $2
            AND NOT EXISTS (SELECT 1 FROM user_word_progress p WHERE p.user_id = $1 AND p.word_id = w.word_id)
        ORDER BY w.position LIMIT 10";
    cx.db.column(SQL, &[&cx.user.id, &deck_id]).await
}

async fn plan_hard(cx: &Cx, deck_id: &str) -> Result<Planned> {
    const SQL: &str =
        "SELECT p.word_id FROM user_word_progress p JOIN deck_words w ON w.word_id = p.word_id AND w.deck_id = $2
        WHERE p.user_id = $1 ORDER BY p.difficulty DESC NULLS LAST, p.lapses DESC, w.position LIMIT $3";
    let (deck, hardest) = together!(
        visible(&cx.db, &cx.settings, &cx.user, deck_id),
        cx.db.column::<String>(SQL, &[&cx.user.id, &deck_id, &HARD_CARDS]),
    )?;
    if hardest.is_empty() {
        return Err(Error::conflict("nothing_to_practice", "No words met yet"));
    }
    Ok(Planned { kind: "hard", deck_id: deck.id, plan: plan_cards(&hardest, &[]), ..Planned::default() })
}

async fn plan_to_spell(cx: &Cx, request: &Spelling) -> Result<Planned> {
    let (deck, words) = together!(
        visible(&cx.db, &cx.settings, &cx.user, &request.deck_id),
        spelling::load(&cx.db, &cx.user, &request.deck_id, cx.now, &cx.zone),
    )?;
    // «Все слова» is all of them (ADR 0108); a number is for the other sets.
    let size = if request.mode == Mode::All { words.deck.len() } else { request.size.0 };
    let chosen = words.pick(request.mode, size, cx.now, &mut rand::rng());
    if chosen.is_empty() {
        return Err(Error::conflict("nothing_to_spell", "No words to spell in this set"));
    }
    let rows = cx.db.rows("SELECT id, headword FROM words WHERE id = ANY($1)", &[&chosen]).await?;
    let headwords = rows.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
    let headwords: HashMap<String, String> = headwords.collect::<Result<_>>()?;
    let bank = |word: &str| headwords.get(word).map(|word| letters::tiles(word, &mut rand::rng())).unwrap_or_default();
    let today: HashSet<&String> = words.today.iter().collect();
    Ok(Planned {
        kind: "spelling",
        deck_id: deck.id,
        plan: plan_spelling(&chosen, bank),
        spelling_words: Some(chosen.iter().filter(|word| today.contains(word)).count() as i16),
        ..Planned::default()
    })
}

async fn begin(cx: &Cx, set_aside: Option<Uuid>, new: Planned) -> Result<Json<SessionOut>> {
    const SQL: &str = "INSERT INTO learning_sessions
            (id, user_id, deck_id, kind, plan, started_at, day_target, promised_days, spelling_words)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
    if let Some(open) = set_aside {
        cx.db.begin();
        cx.db.run("UPDATE learning_sessions SET set_aside_at = $2 WHERE id = $1", &[&open, &At(cx.now)]).await?;
    }
    let id = Uuid::new_v4();
    let plan = Jsonb(new.plan);
    let started = At(cx.now);
    let params: [slovar_kit::db::Param<'_>; 9] = [
        &id,
        &cx.user.id,
        &new.deck_id,
        &new.kind,
        &plan,
        &started,
        &new.day_target,
        &new.promised_days,
        &new.spelling_words,
    ];
    let (stored, cards) = join!(cx.db.run(SQL, &params), cards(cx, plan.0.iter().map(|step| &step.word_id)));
    match stored {
        // A double tap, or another device: the lesson it opened is the one.
        Err(error) if error.is_duplicate() => {
            cx.db.rollback().await?;
            let (open, _) = open(cx, new.kind == "spelling").await?.ok_or(error)?;
            present(cx, open).await.map(Json)
        }
        Err(error) => Err(error),
        Ok(_) => {
            cx.db.commit().await?;
            let session = Session { id, kind: new.kind.into(), deck_id: Some(new.deck_id), plan, completed_at: None };
            Ok(Json(presented(cx, session, &cards?, &HashMap::new())))
        }
    }
}

// --- answering ---

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptIn {
    exercise_id: Text<0, 8>,
    response: Response,
}

/// The exercise's word and where the learner stands on it.
async fn known(cx: &Cx, session: Uuid, exercise: &str) -> Result<Option<Known>> {
    const SQL: &str = concat!(
        "SELECT ",
        known_columns!(),
        "
        FROM learning_sessions s CROSS JOIN LATERAL jsonb_array_elements(s.plan) AS step
        JOIN words w ON w.id = step->>'word_id'
        LEFT JOIN user_word_progress p ON p.word_id = w.id AND p.user_id = s.user_id
        LEFT JOIN spelling_progress l ON l.word_id = w.id AND l.user_id = s.user_id
        WHERE s.id = $1 AND s.user_id = $2 AND step->>'id' = $3"
    );
    cx.db.first(SQL, &[&session, &cx.user.id, &exercise]).await
}

fn exercise_not_found() -> Error {
    Error::missing("exercise_not_found", "Exercise not found in this session")
}

async fn answer(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<AttemptIn>) -> Result<Json<Outcome>> {
    cx.count(&ANSWERS, cx.settings.attempts_per_minute)?;
    let (session, known, attempts) = together!(owned(&cx, id), known(&cx, id, &body.exercise_id), attempts(&cx, id))?;
    let mut plan = session.plan.0;
    let index = plan.iter().position(|step| step.id == *body.exercise_id).ok_or_else(exercise_not_found)?;
    let mut known = known.ok_or_else(exercise_not_found)?;
    if let Some(answered) = attempts.get(&*body.exercise_id) {
        // A retry, a double tap, a second device: the first answer stands.
        return Ok(Json(Outcome::of(answered, &known.word.headword)));
    }
    if session.completed_at.is_some() {
        return Err(Error::conflict("session_completed", "This session is already complete"));
    }
    if index != attempts.len() {
        return Err(Error::conflict("out_of_order", "Answer the exercises in order"));
    }
    let step = plan[index].clone();
    if step.is_spelling() != matches!(body.response, Response::Spelling(_)) {
        return Err(Error::invalid("wrong_response", "This exercise takes a different kind of answer"));
    }
    let lesson = Lesson { id, practice: session.kind == "hard", plan: &mut plan, plan_changed: false };
    let done = match &body.response {
        Response::Spelling(spelling) => {
            let correct = answer::spell(&cx.db, &cx.user, lesson, index, &mut known, spelling, cx.now).await;
            correct.map(|correct| Outcome {
                exercise_id: step.id,
                rating: None,
                next_due_at: None,
                correct: Some(correct),
                answer: Some(known.word.headword.clone()),
                inserted: Vec::new(),
            })
        }
        Response::Rating(rating) => {
            let rating = rating.rating.0 as i16;
            let repeat = attempts.values().any(|a| a.word_id == step.word_id && a.exercise_type == "card");
            let rated = answer::rate(&cx.db, &cx.user, lesson, index, &mut known, rating, repeat, true, cx.now).await;
            rated.map(|rated| {
                let again = |index: usize| Inserted {
                    index,
                    exercise: exercise(&cx, &plan[index], &known.word, Some(&rated.card)),
                };
                Outcome {
                    exercise_id: step.id,
                    rating: Some(rating),
                    next_due_at: Some(At(rated.due_at)),
                    correct: None,
                    answer: None,
                    inserted: rated.again.map(again).into_iter().collect(),
                }
            })
        }
    };
    match done {
        // Another device answered this showing a moment ago.
        Err(error) if error.is_duplicate() => {
            let attempts = self::attempts(&cx, id).await?;
            let answered = attempts.get(&*body.exercise_id).ok_or(error)?;
            Ok(Json(Outcome::of(answered, &known.word.headword)))
        }
        done => done.map(Json),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HintIn {
    position: Int<0, 63>,
}

/// The letter of one slot (ADR 0016). One hint a card: the same slot gives the same letter again,
/// any other is refused, so a word is never drawn out letter by letter.
async fn hint(cx: Cx, Path((id, exercise)): Path<(Uuid, Text<0, 8>)>, Body(body): Body<HintIn>) -> Result<Json<Hint>> {
    cx.count(&ANSWERS, cx.settings.attempts_per_minute)?;
    let (session, known, attempts) = together!(owned(&cx, id), known(&cx, id, &exercise), attempts(&cx, id))?;
    let mut plan = session.plan.0;
    let step = plan.iter_mut().find(|step| step.id == *exercise && step.is_spelling());
    let (Some(step), Some(known)) = (step, known) else {
        return Err(Error::missing("exercise_not_found", "No spelling card with this id in this session"));
    };
    let word = letters::letters(&known.word.headword);
    let position = body.position.0 as usize;
    let no_letter = || Error::invalid("no_such_letter", "The word has no letter there");
    if let Some(given) = step.hint {
        if given != position {
            return Err(Error::conflict("hint_used", "This card's hint has already been used"));
        }
        return hinted(&word, position).map(Json).ok_or_else(no_letter);
    }
    if session.completed_at.is_some() || attempts.contains_key(&step.id) {
        return Err(Error::conflict("already_answered", "This card is already answered"));
    }
    let hint = hinted(&word, position).ok_or_else(no_letter)?;
    step.hint = Some(position);
    cx.db.run("UPDATE learning_sessions SET plan = $2 WHERE id = $1", &[&id, &Jsonb(&plan)]).await?;
    Ok(Json(hint))
}

// --- finishing ---

#[derive(Serialize)]
struct Summary {
    session_id: Uuid,
    kind: String,
    deck_id: Option<String>,
    words: Vec<SummaryWord>,
    new_words: usize,
    reviewed_words: usize,
    ratings: Ratings,
    spelling_today: Option<Standing>,
    spelling: Option<SpellingSummary>,
}

#[derive(Serialize)]
struct SummaryWord {
    word: Word,
    rating: i16,
    lowest_rating: i16,
    showings: usize,
    next_review_at: At,
}

#[derive(Default, Serialize)]
struct Ratings {
    again: usize,
    hard: usize,
    good: usize,
    easy: usize,
}

#[derive(Serialize)]
struct SpellingSummary {
    words: usize,
    first_try: usize,
    needs_practice: usize,
}

async fn complete(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Summary>> {
    let (session, attempts) = together!(owned(&cx, id), attempts(&cx, id))?;
    let plan = &session.plan.0;
    if attempts.len() < plan.len() {
        return Err(Error::conflict("session_incomplete", "Some cards have not been rated"));
    }
    let flashcards = || plan.iter().filter(|step| !step.is_spelling());
    const FINISH: &str = "UPDATE learning_sessions SET completed_at = $2 WHERE id = $1 AND completed_at IS NULL";
    let finished = At(cx.now);
    let (_, cards, spelling_today) = together!(
        async { if session.completed_at.is_none() { cx.db.run(FINISH, &[&id, &finished]).await } else { Ok(0) } },
        cards(&cx, flashcards().map(|step| &step.word_id)),
        async {
            let Some(deck_id) = &session.deck_id else { return Ok(None) };
            spelling::standing(&cx.db, &cx.user, deck_id, cx.now, &cx.zone, Some(id)).await.map(Some)
        },
    )?;
    let mut words: Vec<SummaryWord> = Vec::new();
    let mut ratings = Ratings::default();
    for attempt in flashcards().filter_map(|step| attempts.get(&step.id)) {
        let rating = attempt.rating.unwrap_or(0);
        match rating {
            1 => ratings.again += 1,
            2 => ratings.hard += 1,
            3 => ratings.good += 1,
            4 => ratings.easy += 1,
            _ => {}
        }
        if let Some(seen) = words.iter_mut().find(|seen| seen.word.id == attempt.word_id) {
            seen.rating = rating;
            seen.lowest_rating = seen.lowest_rating.min(rating);
            seen.showings += 1;
        } else if let Some((word, Some(card))) = cards.get(&attempt.word_id) {
            let next_review_at = At(card.due_at);
            words.push(SummaryWord { word: word.clone(), rating, lowest_rating: rating, showings: 1, next_review_at });
        }
    }
    let spelled: Vec<_> =
        plan.iter().filter(|step| step.is_spelling()).filter_map(|step| attempts.get(&step.id)).collect();
    let right = spelled.iter().filter(|attempt| attempt.correct == Some(true)).count();
    let reviewed = attempts.values().filter(|attempt| attempt.was_review);
    Ok(Json(Summary {
        session_id: id,
        words,
        new_words: flashcards().filter(|step| step.new).count(),
        reviewed_words: reviewed.map(|attempt| &attempt.word_id).collect::<HashSet<_>>().len(),
        ratings,
        spelling_today,
        spelling: (!spelled.is_empty()).then(|| SpellingSummary {
            words: spelled.len(),
            first_try: right,
            needs_practice: spelled.len() - right,
        }),
        kind: session.kind,
        deck_id: session.deck_id,
    }))
}
