//! Taking a group's spelling test (ADR 0046, 0048). A `test` happens once an opening and its score
//! is the group's to see; `practice` is unlimited, untimed and private.
//!
//! The server is the only clock and the only source of order: the deadline and the shuffled
//! questions are saved at the start. A student who never comes back still gets a result: any look
//! at the test closes attempts whose time ran out.

use super::membership;
use super::tests::{Test, given, not_given};
use crate::study::lesson::{Prompt, Separator, separators};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use jiff::{SignedDuration, Timestamp};
use rand::SeedableRng;
use rand::distr::{Alphanumeric, SampleString};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use slovar_core::{days, ladder, spelling};
use slovar_kit::input::{Int, Path, Query, Text};
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, record, together};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/test-attempts/{attempt_id}", get(show))
        .route("/api/test-attempts/{attempt_id}/questions/{question_id}", put(save))
        .route("/api/test-attempts/{attempt_id}/submit", post(submit))
        .route("/api/test-attempts/{attempt_id}/answers", post(answer))
        .route("/api/test-attempts/{attempt_id}/skips", post(skip))
}

/// How late an answer may arrive: the screen locked at the deadline, so this only saves one stuck
/// in a slow or retried request, which would otherwise cost a student a word.
pub const GRACE: SignedDuration = SignedDuration::from_secs(20);
/// A word skipped this many times doesn't come back.
const FINAL_SKIP: i16 = 2;

/// Whole numbers, so 8 of 10 at 80% can't miss by a rounding error.
pub fn is_pass(correct: i16, total: i16, pass_percent: i16) -> bool {
    total > 0 && i32::from(correct) * 100 >= i32::from(pass_percent) * i32::from(total)
}

record! {
    pub struct Attempt {
        pub id: Uuid,
        pub test_id: Uuid,
        pub member_id: Uuid,
        pub kind: String,
        pub opening: i16,
        pub started_at: At,
        pub deadline_at: Option<At>,
        pub finished_at: Option<At>,
        pub correct: Option<i16>,
        pub total: Option<i16>,
    }
}

/// [`Attempt`]'s columns, of `test_attempts x`.
macro_rules! attempt_columns {
    () => {
        "x.id, x.test_id, x.member_id, x.kind, x.opening, x.started_at, x.deadline_at, x.finished_at, x.correct, x.total"
    };
}
pub(crate) use attempt_columns;

impl Attempt {
    pub fn is_test(&self) -> bool {
        self.kind == "test"
    }

    pub fn points(&self) -> (i16, i16) {
        (self.correct.unwrap_or(0), self.total.unwrap_or(0))
    }
}

/// Unfinished, though its deadline has come.
pub fn is_over(attempt: &Attempt, now: Timestamp) -> bool {
    attempt.finished_at.is_none() && attempt.deadline_at.is_some_and(|deadline| now >= deadline.0)
}

record! {
    pub struct TestWord { pub id: String, pub headword: String, pub translation: String, pos: String }
}

/// The deck's words in its order, without any that has no letters to build.
pub async fn spellable(db: &Db, deck_id: &str) -> Result<Vec<TestWord>> {
    const SQL: &str = "SELECT w.id, w.headword, w.translation, w.pos FROM words w JOIN deck_words d ON d.word_id = w.id
        WHERE d.deck_id = $1 ORDER BY d.position";
    let mut words = db.all::<TestWord>(SQL, &[&deck_id]).await?;
    words.retain(|word| !spelling::letters(&word.headword).is_empty());
    Ok(words)
}

// --- finishing ---

/// Closes attempts: scores what was saved (a word never answered counts as wrong), and puts a
/// timed test's misses among the student's «Трудные» (ADR 0048), whoever's look closed it. Closing
/// one already closed changes nothing.
pub async fn close(db: &Db, attempts: &[Uuid], now: Timestamp) -> Result<()> {
    db.begin();
    finish(db, attempts, now).await?;
    db.commit().await
}

async fn finish(db: &Db, attempts: &[Uuid], now: Timestamp) -> Result<()> {
    // Locked first and scored after: an answer being saved this moment is counted.
    const LOCK: &str = "SELECT id FROM test_attempts WHERE id = ANY($1) AND finished_at IS NULL ORDER BY id FOR UPDATE";
    let open: Vec<Uuid> = db.column(LOCK, &[&attempts]).await?;
    if open.is_empty() {
        return Ok(());
    }
    // A word the time ran out on says nothing either way; a right one moves nothing: only practice
    // moves a word up.
    const MISSED: &str = "SELECT m.user_id, u.time_zone, q.word_id, least($2, x.deadline_at) AS at, l.last_spelled_at
        FROM test_attempts x JOIN group_members m ON m.id = x.member_id JOIN users u ON u.id = m.user_id
        JOIN test_questions q ON q.attempt_id = x.id JOIN words w ON w.id = q.word_id
        LEFT JOIN spelling_progress l ON l.user_id = m.user_id AND l.word_id = q.word_id
        WHERE x.id = ANY($1) AND x.kind = 'test'
            AND (q.correct IS FALSE OR (q.answered_at IS NULL AND q.skips > 0))
        ORDER BY m.user_id, q.word_id";
    const SCORE: &str =
        "UPDATE test_attempts x SET finished_at = least($2, x.deadline_at), correct = s.correct, total = s.total
        FROM (SELECT attempt_id, count(*) FILTER (WHERE correct) AS correct, count(*) AS total
            FROM test_questions WHERE attempt_id = ANY($1) GROUP BY attempt_id) s
        WHERE x.id = s.attempt_id";
    let moment = At(now);
    let (missed, _) = together!(db.all::<Missed>(MISSED, &[&open, &moment]), db.run(SCORE, &[&open, &moment]))?;
    if missed.is_empty() {
        return Ok(());
    }
    const PLACE: &str = "INSERT INTO spelling_progress AS l (user_id, word_id, rung, due_at, last_spelled_at, misses)
        SELECT user_id, word_id, 0, due_at, spelled_at, 1
        FROM unnest($1::uuid[], $2::text[], $3::timestamptz[], $4::timestamptz[]) AS n (user_id, word_id, due_at, spelled_at)
        ON CONFLICT (user_id, word_id) DO UPDATE SET rung = 0, due_at = excluded.due_at,
            last_spelled_at = excluded.last_spelled_at, misses = l.misses + 1";
    let (mut users, mut words, mut due, mut spelled) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for miss in missed {
        let zone = miss.time_zone.as_deref().and_then(days::zone).unwrap_or(jiff::tz::TimeZone::UTC);
        // Earlier than a try already recorded: it moves the word as of that later one (ADR 0062).
        let moment = miss.last_spelled_at.map_or(miss.at, |last| last.max(miss.at));
        users.push(miss.user_id);
        words.push(miss.word_id);
        due.push(At(ladder::after(None, false, moment.0, &zone).due_at));
        spelled.push(moment);
    }
    db.run(PLACE, &[&users, &words, &due, &spelled]).await.map(drop)
}

record! {
    struct Missed { user_id: Uuid, time_zone: Option<String>, word_id: String, at: At, last_spelled_at: Option<At> }
}

// --- one attempt ---

record! {
    struct Question {
        key: String,
        word_id: String,
        headword: String,
        translation: String,
        pos: String,
        answer: Option<String>,
        correct: Option<bool>,
        answered_at: Option<At>,
        skips: i16,
    }
}

impl Question {
    fn answered(&self) -> bool {
        self.answered_at.is_some()
    }

    fn saved(&self) -> Option<String> {
        self.answer.clone().filter(|_| self.answered())
    }
}

/// An attempt with everything needed to show it.
struct Taking {
    attempt: Attempt,
    deck_id: String,
    title: String,
    pass_percent: i16,
    questions: Vec<Question>,
}

/// Mine. Anyone else's looks missing, as does one erased by a change of the test's words or of a
/// deck taken back.
async fn mine(cx: &Cx, id: Uuid) -> Result<Taking> {
    const SQL: &str = concat!(
        "SELECT ",
        attempt_columns!(),
        ", a.deck_id, d.title, t.pass_percent
        FROM test_attempts x JOIN group_tests t ON t.id = x.test_id JOIN deck_assignments a ON a.id = t.assignment_id
        JOIN decks d ON d.id = a.deck_id JOIN group_members m ON m.id = x.member_id
        WHERE x.id = $1 AND m.user_id = $2 AND a.removed_at IS NULL"
    );
    let (row, questions) = together!(cx.db.opt(SQL, &[&id, &cx.user.id]), questions(&cx.db, id))?;
    let row = row.ok_or_else(|| Error::missing("attempt_not_found", "This attempt no longer exists"))?;
    Ok(Taking {
        attempt: slovar_kit::db::Record::read(&row)?,
        deck_id: row.try_get("deck_id")?,
        title: row.try_get("title")?,
        pass_percent: row.try_get("pass_percent")?,
        questions,
    })
}

async fn questions(db: &Db, attempt: Uuid) -> Result<Vec<Question>> {
    const SQL: &str = "SELECT key, word_id, headword, translation, pos, answer, correct, answered_at, skips
        FROM test_questions WHERE attempt_id = $1 ORDER BY position";
    db.all(SQL, &[&attempt]).await
}

/// The next word in the attempt's order; skipped words come back once the others are done.
fn next(questions: &[Question]) -> Option<usize> {
    let waiting = questions.iter().enumerate().filter(|(_, q)| !q.answered() && q.skips < FINAL_SKIP);
    waiting.min_by_key(|(place, question)| (question.skips, *place)).map(|(place, _)| place)
}

#[derive(Serialize)]
pub struct AttemptOut {
    id: Uuid,
    kind: String,
    deck_id: String,
    title: String,
    /// Words answered or skipped at least once.
    answered: usize,
    total: usize,
    deadline_at: Option<At>,
    /// The word was skipped once and has come back.
    returning: bool,
    /// Exactly one of these: the word shown, or how it went.
    question: Option<Exercise>,
    result: Option<Outcome>,
    position: Option<usize>,
    answer: Option<String>,
    /// While it runs, every word's state: the device moves between words at once.
    words: Vec<WordState>,
}

/// A word as the student gets it: the meaning only, under a key; no word and no word's id.
#[derive(Serialize)]
struct Exercise {
    id: String,
    r#type: &'static str,
    prompt: Prompt,
    slots: usize,
    separators: Vec<Separator>,
    tiles: Vec<String>,
    hint: Option<()>,
    pronunciation: Option<()>,
}

#[derive(Serialize)]
struct WordState {
    translation: String,
    state: &'static str,
    exercise: Exercise,
    answer: Option<String>,
}

#[derive(Serialize)]
struct Outcome {
    correct: i16,
    total: i16,
    /// Practice has no pass mark.
    passed: Option<bool>,
    pass_percent: Option<i16>,
    timed_out: bool,
    mistakes: Vec<Mistake>,
}

#[derive(Serialize)]
struct Mistake {
    translation: String,
    word: String,
    /// None: never answered.
    answer: Option<String>,
    skipped: bool,
}

fn exercise(attempt: Uuid, question: &Question) -> Exercise {
    // Fixed by attempt and word: going back to a question finds its tiles where they were.
    let seed = Sha256::digest(format!("{attempt}:{}", question.word_id));
    Exercise {
        id: question.key.clone(),
        r#type: "spelling",
        prompt: Prompt { translation: question.translation.clone(), pos: question.pos.clone() },
        slots: spelling::letters(&question.headword).len(),
        separators: separators(&question.headword),
        tiles: spelling::tiles(&question.headword, &mut StdRng::from_seed(seed.into())),
        hint: None,
        pronunciation: None,
    }
}

impl Taking {
    /// `at`: the word in that place, for going back and forth; without it, the next one to do.
    fn shown(self, at: Option<usize>) -> AttemptOut {
        let Self { attempt, deck_id, title, pass_percent, questions } = self;
        let mut out = AttemptOut {
            id: attempt.id,
            deck_id,
            title,
            answered: questions.iter().filter(|q| q.answered() || q.skips > 0).count(),
            total: questions.len(),
            deadline_at: attempt.deadline_at.filter(|_| attempt.finished_at.is_none()),
            returning: false,
            question: None,
            result: None,
            position: None,
            answer: None,
            words: Vec::new(),
            kind: attempt.kind.clone(),
        };
        if attempt.finished_at.is_none() {
            let last = questions.len().saturating_sub(1);
            let place = at.map_or_else(|| next(&questions).unwrap_or(0), |at| at.min(last));
            if let Some(current) = questions.get(place) {
                out.returning = at.is_none() && current.skips > 0 && !current.answered();
                out.answer = current.saved();
                out.question = Some(exercise(attempt.id, current));
                out.position = Some(place);
            }
            let state = |question: &Question| WordState {
                translation: question.translation.clone(),
                state: if question.answered() {
                    "answered"
                } else if question.skips > 0 {
                    "skipped"
                } else {
                    "empty"
                },
                exercise: exercise(attempt.id, question),
                answer: question.saved(),
            };
            out.words = questions.iter().map(state).collect();
            return out;
        }
        let (correct, total) = attempt.points();
        let mistake = |question: Question| Mistake {
            skipped: !question.answered() && question.skips > 0,
            translation: question.translation,
            word: question.headword,
            answer: question.answer,
        };
        out.result = Some(Outcome {
            correct,
            total,
            passed: attempt.is_test().then(|| is_pass(correct, total, pass_percent)),
            pass_percent: attempt.is_test().then_some(pass_percent),
            timed_out: questions.iter().any(|q| !q.answered() && q.skips == 0),
            mistakes: questions.into_iter().filter(|q| q.correct != Some(true)).map(mistake).collect(),
        });
        out
    }
}

#[derive(Deserialize)]
struct Place {
    at: Option<Int<0, 500>>,
}

impl Place {
    fn index(&self) -> Option<usize> {
        self.at.map(|at| at.0 as usize)
    }
}

async fn show(cx: Cx, Path(id): Path<Uuid>, Query(place): Query<Place>) -> Result<Json<AttemptOut>> {
    let mut taking = mine(&cx, id).await?;
    if is_over(&taking.attempt, cx.now) {
        close(&cx.db, &[id], cx.now).await?;
        taking = mine(&cx, id).await?;
    }
    Ok(Json(taking.shown(place.index())))
}

// --- starting ---

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Test,
    Practice,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    kind: Kind,
}

/// Starts, or returns the attempt already running with its order and deadline: safe to repeat.
pub async fn start(
    cx: Cx,
    Path((group_id, deck_id)): Path<(Uuid, String)>,
    Body(body): Body<Start>,
) -> Result<Json<AttemptOut>> {
    // Mine that are unfinished, or finished in the test's present opening.
    const TRIED: &str = concat!(
        "SELECT ",
        attempt_columns!(),
        " FROM test_attempts x JOIN group_tests t ON t.id = x.test_id JOIN deck_assignments a ON a.id = t.assignment_id
        JOIN group_members m ON m.id = x.member_id
        WHERE a.group_id = $1 AND a.deck_id = $2 AND a.removed_at IS NULL AND m.user_id = $3
            AND (x.finished_at IS NULL OR (x.kind = 'test' AND x.opening = t.opening))"
    );
    let db = &cx.db;
    let tried = async || db.all::<Attempt>(TRIED, &[&group_id, &deck_id, &cx.user.id]).await;
    let (group, given, mut mine, mut words) = together!(
        membership(db, &cx.user, group_id),
        given(db, group_id, &deck_id),
        tried(),
        spellable(db, &deck_id),
    )?;
    let given = given.ok_or_else(not_given)?;
    let test = given.test.ok_or_else(|| Error::missing("test_not_found", "This deck has no test yet"))?;
    if let Some(over) = mine.iter().find(|attempt| is_over(attempt, cx.now)) {
        close(db, &[over.id], cx.now).await?;
        mine = tried().await?;
    }
    let timed = body.kind == Kind::Test;
    let running = |timed| mine.iter().find(move |a| a.finished_at.is_none() && a.is_test() == timed);
    if let Some(running) = running(timed).filter(|_| timed || self::none(running(true))) {
        // Even from an earlier opening: its clock is still going.
        return self::mine(&cx, running.id).await.map(|taking| Json(taking.shown(None)));
    }
    if timed {
        if !test.is_open {
            return Err(Error::conflict("test_closed", "The test is not open"));
        }
        if mine.iter().any(|attempt| attempt.finished_at.is_some()) {
            return Err(Error::conflict("already_taken", "The test can be taken once each time it opens"));
        }
    } else if running(true).is_some() {
        // Practice shows the right words at its end, so it waits for the timed test to finish.
        return Err(Error::conflict("test_running", "Finish the test first"));
    }
    words.retain(|word| test.word_ids.0.contains(&word.id));
    if words.is_empty() {
        return Err(Error::conflict("no_words", "There are no words to test"));
    }
    words.shuffle(&mut rand::rng());
    let id = match create(&cx, &test, group.member_id, timed, &words).await {
        Ok(id) => id,
        // Another tab has just made it.
        Err(error) if error.is_duplicate() => {
            let made = tried().await?.into_iter().find(|a| a.finished_at.is_none() && a.is_test() == timed);
            made.ok_or_else(|| Error::conflict("attempt_conflict", "Try again"))?.id
        }
        Err(error) => return Err(error),
    };
    self::mine(&cx, id).await.map(|taking| Json(taking.shown(None)))
}

fn none<T>(value: Option<T>) -> bool {
    value.is_none()
}

/// A new attempt with its own shuffle saved.
async fn create(cx: &Cx, test: &Test, member: Uuid, timed: bool, words: &[TestWord]) -> Result<Uuid> {
    const SQL: &str = "WITH attempt AS (
            INSERT INTO test_attempts (id, test_id, member_id, kind, opening, started_at, deadline_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
        )
        INSERT INTO test_questions (attempt_id, key, word_id, position, headword, translation, pos)
        SELECT $1, n.key, w.id, n.place - 1, w.headword, w.translation, w.pos
        FROM unnest($8::text[], $9::text[]) WITH ORDINALITY AS n (key, word_id, place) JOIN words w ON w.id = n.word_id";
    let id = Uuid::new_v4();
    let kind = if timed { "test" } else { "practice" };
    let opening = if timed { test.opening } else { 0 };
    let deadline = timed.then(|| At(cx.now + SignedDuration::from_mins(test.minutes.into())));
    let keys: Vec<String> = words.iter().map(|_| Alphanumeric.sample_string(&mut rand::rng(), 8)).collect();
    let ids: Vec<&str> = words.iter().map(|word| word.id.as_str()).collect();
    let started = At(cx.now);
    cx.db.run(SQL, &[&id, &test.id, &member, &kind, &opening, &started, &deadline, &keys, &ids]).await?;
    Ok(id)
}

// --- answering ---

/// What happens to one word.
enum Change<'a> {
    /// Kept until the attempt is handed in: the learner may come back and change it.
    Save(Option<&'a str>),
    /// The first answer stands.
    Answer(&'a str),
    Skip {
        /// The word has come back: skipping it now is final.
        again: bool,
    },
}

/// Applies a change unless the time is up. The attempt's row is held while the word changes, so
/// the last word and the clock can't pass each other. Returns whether the attempt is finished.
async fn change(cx: &Cx, taking: &Taking, key: &str, change: Change<'_>) -> Result<()> {
    const SQL: &str =
        "UPDATE test_questions q SET answer = $3, correct = $4, answered_at = $5, skips = greatest(q.skips, $6)
        FROM (SELECT id FROM test_attempts WHERE id = $1 AND finished_at IS NULL FOR UPDATE) x
        WHERE q.attempt_id = x.id AND q.key = $2 AND ($7 OR q.answered_at IS NULL)";
    let attempt = &taking.attempt;
    if attempt.finished_at.is_some() || attempt.deadline_at.is_some_and(|deadline| cx.now > deadline.0 + GRACE) {
        return Ok(());
    }
    let question = taking.questions.iter().find(|question| question.key == key);
    let question = question.ok_or_else(|| Error::missing("question_not_found", "No such question in this attempt"))?;
    let (answer, skips, replaces) = match change {
        Change::Save(answer) => (answer, i16::from(answer.is_none()), true),
        Change::Answer(answer) => (Some(answer), 0, false),
        Change::Skip { again } => (None, if again { FINAL_SKIP } else { 1 }, false),
    };
    let correct = answer.map(|answer| spelling::is_correct(answer, &question.headword));
    let answered_at = answer.map(|_| At(cx.now));
    cx.db.run(SQL, &[&attempt.id, &key, &answer, &correct, &answered_at, &skips, &replaces]).await.map(drop)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveAnswer {
    /// Null leaves the word empty (skipped).
    #[serde(deserialize_with = "Option::deserialize")]
    answer: Option<Text<1, 80>>,
}

type Key = Text<1, 12>;

/// Nothing finishes here except the clock. Repeating a request saves the same thing again.
async fn save(
    cx: Cx,
    Path((id, question)): Path<(Uuid, Key)>,
    Query(place): Query<Place>,
    Body(body): Body<SaveAnswer>,
) -> Result<Json<AttemptOut>> {
    let taking = mine(&cx, id).await?;
    change(&cx, &taking, &question, Change::Save(body.answer.as_deref())).await?;
    if is_over(&taking.attempt, cx.now) {
        close(&cx.db, &[id], cx.now).await?;
    }
    mine(&cx, id).await.map(|taking| Json(taking.shown(place.index())))
}

async fn one_by_one(cx: Cx, id: Uuid, question: &str, what: Change<'_>) -> Result<Json<AttemptOut>> {
    change(&cx, &mine(&cx, id).await?, question, what).await?;
    let mut taking = mine(&cx, id).await?;
    let done = taking.attempt.finished_at.is_none() && next(&taking.questions).is_none();
    if done || is_over(&taking.attempt, cx.now) {
        close(&cx.db, &[id], cx.now).await?;
        taking = mine(&cx, id).await?;
    }
    Ok(Json(taking.shown(None)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerIn {
    question_id: Key,
    answer: Text<1, 80>,
}

/// Safe to retry: the first answer to a question stands.
async fn answer(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<AnswerIn>) -> Result<Json<AttemptOut>> {
    one_by_one(cx, id, &body.question_id, Change::Answer(&body.answer)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkipIn {
    question_id: Key,
    #[serde(default)]
    again: bool,
}

/// Safe to retry: saying which skip this is makes the same one twice one skip.
async fn skip(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<SkipIn>) -> Result<Json<AttemptOut>> {
    one_by_one(cx, id, &body.question_id, Change::Skip { again: body.again }).await
}

/// Hands the attempt in. A word left empty counts as skipped; once the time is up, a word never
/// reached still counts as one the time ran out on. Repeating it changes nothing.
async fn submit(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<AttemptOut>> {
    const EMPTY: &str =
        "UPDATE test_questions SET skips = greatest(skips, 1) WHERE attempt_id = $1 AND answered_at IS NULL";
    let taking = mine(&cx, id).await?;
    if taking.attempt.finished_at.is_some() {
        return Ok(Json(taking.shown(None)));
    }
    let db = &cx.db;
    db.begin();
    let open = db.opt("SELECT 1 FROM test_attempts WHERE id = $1 AND finished_at IS NULL FOR UPDATE", &[&id]).await?;
    if open.is_some() {
        if !is_over(&taking.attempt, cx.now) {
            db.run(EMPTY, &[&id]).await?;
        }
        finish(db, &[id], cx.now).await?;
    }
    db.commit().await?;
    mine(&cx, id).await.map(|taking| Json(taking.shown(None)))
}
