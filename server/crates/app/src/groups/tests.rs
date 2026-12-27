//! A group's spelling tests (ADR 0046): one per deck of the group, not a live session. The owner
//! chooses the words, the time and the pass mark, and opens it; each member then starts alone.
//! Taking one is in [`attempt`](super::attempt).

use super::attempt::{self, Attempt, close, is_over, is_pass, spellable};
use super::rights::{Action, allowed, can};
use super::{Mine, membership};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use slovar_kit::input::{Int, Path, Text};
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, record, together};
use std::collections::{HashMap, HashSet};
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/groups/{group_id}/tests", get(list))
        .route("/api/groups/{group_id}/tests/{deck_id}", get(show).put(save))
        .route("/api/groups/{group_id}/tests/{deck_id}/setup", get(setup))
        .route("/api/groups/{group_id}/tests/{deck_id}/open", axum::routing::put(open))
        .route("/api/groups/{group_id}/tests/{deck_id}/attempts", post(attempt::start))
        .merge(attempt::routes())
}

const PASS_PERCENT: i16 = 80;
const MINUTES: i16 = 10;
const HISTORY: usize = 100;

record! {
    pub struct Test {
        pub id: Uuid,
        pub word_ids: Jsonb<Vec<String>>,
        pub excluded_word_ids: Jsonb<Vec<String>>,
        pub question_count: Option<i16>,
        pub pass_percent: i16,
        pub minutes: i16,
        pub is_open: bool,
        pub opening: i16,
    }
}

/// A deck given to the group, and its test if one has been set up.
pub struct Given {
    assignment_id: Uuid,
    pub title: String,
    pub test: Option<Test>,
}

pub fn not_given() -> Error {
    Error::missing("test_not_found", "This deck is not in the group")
}

/// One taken back is as good as missing.
pub async fn given(db: &Db, group_id: Uuid, deck_id: &str) -> Result<Option<Given>> {
    const SQL: &str = "SELECT a.id AS assignment_id, d.title, t.id, t.word_ids, t.excluded_word_ids, t.question_count,
            t.pass_percent, t.minutes, t.is_open, t.opening
        FROM deck_assignments a JOIN decks d ON d.id = a.deck_id LEFT JOIN group_tests t ON t.assignment_id = a.id
        WHERE a.group_id = $1 AND a.deck_id = $2 AND a.removed_at IS NULL";
    let Some(row) = db.opt(SQL, &[&group_id, &deck_id]).await? else { return Ok(None) };
    let test = match row.try_get::<_, Option<Uuid>>("id")? {
        Some(_) => Some(<Test as slovar_kit::db::Record>::read(&row)?),
        None => None,
    };
    Ok(Some(Given { assignment_id: row.try_get("assignment_id")?, title: row.try_get("title")?, test }))
}

#[derive(Clone, Copy, Serialize)]
pub struct Score {
    correct: i16,
    total: i16,
    passed: bool,
}

fn score(attempt: &Attempt, pass_percent: i16) -> Score {
    let (correct, total) = attempt.points();
    Score { correct, total, passed: is_pass(correct, total, pass_percent) }
}

/// Whoever sets the test isn't short of a result by not taking it.
fn is_listed(role: &str, took_it: bool) -> bool {
    took_it || !can(role, Action::ManageTests)
}

// --- the list ---

#[derive(Serialize)]
struct Tests {
    can_manage: bool,
    decks: Vec<TestDeck>,
}

#[derive(Serialize)]
struct TestDeck {
    deck_id: String,
    title: String,
    has_test: bool,
    is_open: bool,
    mine: Option<Score>,
    /// This opening still has an attempt for me.
    can_start: bool,
}

record! {
    struct Row { deck_id: String, title: String, test_id: Option<Uuid>, is_open: Option<bool>, pass_percent: Option<i16>, opening: Option<i16> }
}

/// The attempts of a group's tests whose time ran out and whose students never came back.
async fn forgotten(db: &Db, group_id: Uuid, now: At) -> Result<Vec<Uuid>> {
    const SQL: &str = "SELECT x.id FROM test_attempts x JOIN group_tests t ON t.id = x.test_id
        JOIN deck_assignments a ON a.id = t.assignment_id
        WHERE a.group_id = $1 AND a.removed_at IS NULL AND x.finished_at IS NULL AND x.deadline_at < $2";
    let before = At(now.0 - attempt::GRACE);
    db.column(SQL, &[&group_id, &before]).await
}

/// The group's decks. Someone who can't set tests up sees only decks that have one.
async fn list(cx: Cx, Path(group_id): Path<Uuid>) -> Result<Json<Tests>> {
    const DECKS: &str = "SELECT a.deck_id, d.title, t.id AS test_id, t.is_open, t.pass_percent, t.opening
        FROM deck_assignments a JOIN decks d ON d.id = a.deck_id LEFT JOIN group_tests t ON t.assignment_id = a.id
        WHERE a.group_id = $1 AND a.removed_at IS NULL ORDER BY a.assigned_at";
    const MINE: &str = concat!(
        "SELECT DISTINCT ON (x.test_id) ",
        attempt::attempt_columns!(),
        " FROM test_attempts x JOIN group_members m ON m.id = x.member_id
        WHERE m.group_id = $1 AND m.user_id = $2 AND x.kind = 'test' AND x.finished_at IS NOT NULL
        ORDER BY x.test_id, x.opening DESC"
    );
    let db = &cx.db;
    let read = async || {
        together!(
            membership(db, &cx.user, group_id),
            db.all::<Row>(DECKS, &[&group_id]),
            db.all::<Attempt>(MINE, &[&group_id, &cx.user.id]),
            forgotten(db, group_id, At(cx.now)),
        )
    };
    let (mut group, mut decks, mut mine, late) = read().await?;
    if !late.is_empty() {
        close(db, &late, cx.now).await?;
        (group, decks, mine, _) = read().await?;
    }
    let mine: HashMap<Uuid, Attempt> = mine.into_iter().map(|attempt| (attempt.test_id, attempt)).collect();
    let can_manage = can(&group.role, Action::ManageTests);
    let deck = |row: Row| {
        let is_open = row.is_open == Some(true);
        let latest = row.test_id.and_then(|id| mine.get(&id));
        TestDeck {
            deck_id: row.deck_id,
            title: row.title,
            has_test: row.test_id.is_some(),
            is_open,
            can_start: is_open && latest.is_none_or(|latest| Some(latest.opening) != row.opening),
            mine: latest.zip(row.pass_percent).map(|(latest, percent)| score(latest, percent)),
        }
    };
    let decks = decks.into_iter().filter(|row| can_manage || row.test_id.is_some()).map(deck).collect();
    Ok(Json(Tests { can_manage, decks }))
}

// --- the group page's line ---

#[derive(Serialize)]
pub struct LatestTest {
    title: String,
    passed: usize,
    /// Everyone the results list.
    students: usize,
}

/// Whether the group has any test, and how the one last taken went.
pub async fn latest(db: &Db, group_id: Uuid, now: jiff::Timestamp) -> Result<Option<Option<LatestTest>>> {
    // One row a member and test last taken; one without a member when nobody finished any.
    const SQL: &str = "WITH tests AS (
            SELECT t.id, t.pass_percent, d.title FROM group_tests t JOIN deck_assignments a ON a.id = t.assignment_id
            JOIN decks d ON d.id = a.deck_id WHERE a.group_id = $1 AND a.removed_at IS NULL
        ), newest AS (
            SELECT tests.* FROM tests JOIN test_attempts x ON x.test_id = tests.id
            WHERE x.kind = 'test' AND x.finished_at IS NOT NULL ORDER BY x.finished_at DESC LIMIT 1
        )
        SELECT n.title, n.pass_percent, m.role, r.correct, r.total
        FROM (SELECT 1 FROM tests LIMIT 1) AS any_test LEFT JOIN newest n ON true
        LEFT JOIN group_members m ON m.group_id = $1 AND n.id IS NOT NULL
        LEFT JOIN LATERAL (
            SELECT x.correct, x.total FROM test_attempts x WHERE x.test_id = n.id AND x.member_id = m.id
                AND x.kind = 'test' AND x.finished_at IS NOT NULL ORDER BY x.opening DESC LIMIT 1
        ) r ON true";
    let params: [slovar_kit::db::Param<'_>; 1] = [&group_id];
    let (late, mut rows) = together!(forgotten(db, group_id, At(now)), db.rows(SQL, &params))?;
    if !late.is_empty() {
        close(db, &late, now).await?;
        rows = db.rows(SQL, &params).await?;
    }
    let Some(first) = rows.first() else { return Ok(None) };
    let Some(title) = first.try_get::<_, Option<String>>("title")? else { return Ok(Some(None)) };
    let pass_percent: i16 = first.try_get("pass_percent")?;
    let mut found = LatestTest { title, passed: 0, students: 0 };
    for row in &rows {
        let total: Option<i16> = row.try_get("total")?;
        let correct: Option<i16> = row.try_get("correct")?;
        let role: Option<String> = row.try_get("role")?;
        found.students += usize::from(is_listed(role.as_deref().unwrap_or(""), total.is_some()));
        found.passed += usize::from(is_pass(correct.unwrap_or(0), total.unwrap_or(0), pass_percent));
    }
    Ok(Some(Some(found)))
}

// --- one test ---

#[derive(Serialize)]
struct Detail {
    deck_id: String,
    title: String,
    can_manage: bool,
    test: Option<TestSettings>,
    passed: Vec<ResultRow>,
    failed: Vec<ResultRow>,
    not_taken: Vec<ResultRow>,
    mine: MyTest,
}

#[derive(Serialize)]
struct TestSettings {
    words: i64,
    minutes: i16,
    pass_percent: i16,
    is_open: bool,
}

#[derive(Serialize)]
struct ResultRow {
    member_id: Uuid,
    name: String,
    is_me: bool,
    score: Option<Score>,
}

#[derive(Serialize)]
struct MyTest {
    state: &'static str,
    attempt_id: Option<Uuid>,
    deadline_at: Option<At>,
    /// My latest result, whichever opening it came from.
    score: Option<Score>,
    can_start: bool,
    /// An unfinished practice to go back to.
    practice_attempt_id: Option<Uuid>,
    /// Every attempt I finished at this test, newest first.
    history: Vec<Summary>,
}

#[derive(Serialize)]
struct Summary {
    id: Uuid,
    kind: String,
    finished_at: Option<At>,
    correct: i16,
    total: i16,
    /// Practice has no pass mark.
    passed: Option<bool>,
}

record! {
    struct Person { id: Uuid, role: String, name: Option<String> }
}

async fn show(cx: Cx, Path((group_id, deck_id)): Path<(Uuid, String)>) -> Result<Json<Detail>> {
    detail(&cx, group_id, deck_id).await.map(Json)
}

async fn detail(cx: &Cx, group_id: Uuid, deck_id: String) -> Result<Detail> {
    // Everyone's timed attempts and all of mine.
    const ATTEMPTS: &str = concat!(
        "SELECT ",
        attempt::attempt_columns!(),
        " FROM test_attempts x JOIN group_tests t ON t.id = x.test_id JOIN deck_assignments a ON a.id = t.assignment_id
        JOIN group_members m ON m.id = x.member_id
        WHERE a.group_id = $1 AND a.deck_id = $2 AND a.removed_at IS NULL AND (x.kind = 'test' OR m.user_id = $3)
        ORDER BY x.opening"
    );
    const PEOPLE: &str = "SELECT m.id, m.role, u.name FROM group_members m JOIN users u ON u.id = m.user_id
        WHERE m.group_id = $1";
    // The test's words still in the deck: what an attempt starting now would hold.
    const WORDS: &str = "SELECT count(*) FROM deck_words w JOIN deck_assignments a ON a.deck_id = w.deck_id
        JOIN group_tests t ON t.assignment_id = a.id
        WHERE a.group_id = $1 AND a.deck_id = $2 AND a.removed_at IS NULL AND t.word_ids ? w.word_id";
    let db = &cx.db;
    let attempts = async || db.all::<Attempt>(ATTEMPTS, &[&group_id, &deck_id, &cx.user.id]).await;
    let (group, given, mut tried, mut people, words) = together!(
        membership(db, &cx.user, group_id),
        given(db, group_id, &deck_id),
        attempts(),
        db.all::<Person>(PEOPLE, &[&group_id]),
        db.value::<i64>(WORDS, &[&group_id, &deck_id]),
    )?;
    let given = given.ok_or_else(not_given)?;
    let me = group.member_id;
    // My own is over at its deadline: this device has already sent what it had. Someone else's
    // only after the grace, so a look at the results can't cut off an answer still on its way.
    let late = |attempt: &&Attempt| match attempt.member_id == me {
        true => is_over(attempt, cx.now),
        false => is_over(attempt, cx.now - attempt::GRACE - jiff::SignedDuration::from_micros(1)),
    };
    let late: Vec<Uuid> = tried.iter().filter(late).map(|attempt| attempt.id).collect();
    if !late.is_empty() {
        close(db, &late, cx.now).await?;
        tried = attempts().await?;
    }

    let mut detail = Detail {
        deck_id,
        title: given.title,
        can_manage: can(&group.role, Action::ManageTests),
        test: None,
        passed: Vec::new(),
        failed: Vec::new(),
        not_taken: Vec::new(),
        mine: MyTest {
            state: "none",
            attempt_id: None,
            deadline_at: None,
            score: None,
            can_start: false,
            practice_attempt_id: None,
            history: Vec::new(),
        },
    };
    let Some(test) = given.test else { return Ok(detail) };
    // In order of openings, so each member's latest result is the one left.
    let done = tried.iter().filter(|attempt| attempt.is_test() && attempt.finished_at.is_some());
    let finished: HashMap<Uuid, &Attempt> = done.map(|attempt| (attempt.member_id, attempt)).collect();
    // Me first, then by name: a list of friends, never an order of merit (ADR 0039).
    people.sort_by_cached_key(|person| (person.id != me, person.name.as_deref().unwrap_or("").to_lowercase()));
    for person in people {
        let score = finished.get(&person.id).map(|attempt| score(attempt, test.pass_percent));
        if !is_listed(&person.role, score.is_some()) {
            continue;
        }
        let list = match score {
            None => &mut detail.not_taken,
            Some(score) if score.passed => &mut detail.passed,
            Some(_) => &mut detail.failed,
        };
        let name = person.name.unwrap_or_default();
        list.push(ResultRow { member_id: person.id, name, is_me: person.id == me, score });
    }

    let unfinished =
        |timed| tried.iter().find(|a| a.member_id == me && a.finished_at.is_none() && a.is_test() == timed);
    let (running, latest) = (unfinished(true), finished.get(&me).copied());
    detail.mine = MyTest {
        state: if running.is_some() {
            "running"
        } else if latest.is_some() {
            "done"
        } else {
            "none"
        },
        attempt_id: running.or(latest).map(|attempt| attempt.id),
        deadline_at: running.and_then(|attempt| attempt.deadline_at),
        score: latest.filter(|_| running.is_none()).map(|attempt| score(attempt, test.pass_percent)),
        can_start: test.is_open && running.is_none() && latest.is_none_or(|latest| latest.opening != test.opening),
        practice_attempt_id: unfinished(false).map(|attempt| attempt.id),
        history: history(&tried, me, test.pass_percent),
    };
    let Test { minutes, pass_percent, is_open, .. } = test;
    detail.test = Some(TestSettings { words, minutes, pass_percent, is_open });
    Ok(detail)
}

fn history(tried: &[Attempt], me: Uuid, pass_percent: i16) -> Vec<Summary> {
    let mut mine: Vec<&Attempt> = tried.iter().filter(|a| a.member_id == me && a.finished_at.is_some()).collect();
    mine.sort_by_key(|attempt| std::cmp::Reverse((attempt.finished_at, attempt.started_at)));
    let summary = |attempt: &Attempt| {
        let Score { correct, total, passed } = score(attempt, pass_percent);
        let passed = attempt.is_test().then_some(passed);
        Summary { id: attempt.id, kind: attempt.kind.clone(), finished_at: attempt.finished_at, correct, total, passed }
    };
    mine.into_iter().take(HISTORY).map(summary).collect()
}

// --- setting up ---

/// For whoever sets the test up: the only place words' ids reach the web app.
#[derive(Serialize)]
struct Setup {
    title: String,
    words: Vec<SetupWord>,
    saved: bool,
    question_count: Option<i16>,
    excluded_word_ids: Vec<String>,
    pass_percent: i16,
    minutes: i16,
    /// Timed attempts that a change of words would erase.
    results: i64,
}

#[derive(Serialize)]
struct SetupWord {
    id: String,
    headword: String,
    translation: String,
}

async fn to_set_up(cx: &Cx, group_id: Uuid, deck_id: &str) -> Result<(Given, Vec<attempt::TestWord>, i64)> {
    const RESULTS: &str = "SELECT count(*) FROM test_attempts x JOIN group_tests t ON t.id = x.test_id
        JOIN deck_assignments a ON a.id = t.assignment_id
        WHERE a.group_id = $1 AND a.deck_id = $2 AND a.removed_at IS NULL AND x.kind = 'test'";
    let db = &cx.db;
    let (group, given, words, results): (Mine, _, _, _) = together!(
        membership(db, &cx.user, group_id),
        given(db, group_id, deck_id),
        spellable(db, deck_id),
        db.value::<i64>(RESULTS, &[&group_id, &deck_id]),
    )?;
    let given = given.ok_or_else(not_given)?;
    allowed(&group.role, Action::ManageTests)?;
    Ok((given, words, results))
}

async fn setup(cx: Cx, Path((group_id, deck_id)): Path<(Uuid, String)>) -> Result<Json<Setup>> {
    let (given, words, results) = to_set_up(&cx, group_id, &deck_id).await?;
    let words = words.into_iter();
    let words = words.map(|word| SetupWord { id: word.id, headword: word.headword, translation: word.translation });
    let test = given.test;
    Ok(Json(Setup {
        title: given.title,
        words: words.collect(),
        saved: test.is_some(),
        question_count: test.as_ref().and_then(|test| test.question_count),
        pass_percent: test.as_ref().map_or(PASS_PERCENT, |test| test.pass_percent),
        minutes: test.as_ref().map_or(MINUTES, |test| test.minutes),
        excluded_word_ids: test.map(|test| test.excluded_word_ids.0).unwrap_or_default(),
        results,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveTest {
    /// None: every word not excluded.
    #[serde(default)]
    question_count: Option<Int<1, 30000>>,
    #[serde(default)]
    excluded_word_ids: Vec<Text<0, 64>>,
    #[serde(default = "pass_percent")]
    pass_percent: Int<1, 100>,
    #[serde(default = "minutes")]
    minutes: Int<1, 180>,
    /// Other words mean the results so far no longer compare: erasing them must be asked for.
    #[serde(default)]
    reset: bool,
}

fn pass_percent() -> Int<1, 100> {
    Int(PASS_PERCENT.into())
}

fn minutes() -> Int<1, 180> {
    Int(MINUTES.into())
}

/// The words of a test. A draw already made stays while it still fits: saving the same settings
/// must not give everyone other words.
fn chosen(test: Option<&Test>, mut pool: Vec<String>, count: Option<i16>) -> Vec<String> {
    let Some(count) = count else { return pool };
    if let Some(test) = test.filter(|test| test.question_count == Some(count))
        && test.word_ids.0.iter().all(|word| pool.contains(word))
    {
        return test.word_ids.0.clone();
    }
    pool.shuffle(&mut rand::rng());
    pool.truncate(count as usize);
    pool
}

async fn save(cx: Cx, path: Path<(Uuid, String)>, Body(body): Body<SaveTest>) -> Result<Json<Setup>> {
    let Path((group_id, deck_id)) = &path;
    if body.excluded_word_ids.len() > 1000 {
        return Err(Error::invalid("invalid_request", "Invalid fields: excluded_word_ids"));
    }
    let (given, words, results) = to_set_up(&cx, *group_id, deck_id).await?;
    let left_out: HashSet<&str> = body.excluded_word_ids.iter().map(|word| &**word).collect();
    let (mut excluded, pool): (Vec<String>, Vec<String>) =
        words.into_iter().map(|word| word.id).partition(|word| left_out.contains(word.as_str()));
    excluded.sort();
    if pool.is_empty() {
        return Err(Error::invalid("no_words", "A test needs at least one word"));
    }
    let count = body.question_count.map(|count| count.0 as i16);
    if count.is_some_and(|count| count as usize > pool.len()) {
        let there_are = format!("There are only {} words to choose from", pool.len());
        return Err(Error::invalid("too_many_words", there_are));
    }
    let test = given.test.as_ref();
    let words = chosen(test, pool, count);
    let same = |test: &Test| words.iter().collect::<HashSet<_>>() == test.word_ids.0.iter().collect::<HashSet<_>>();
    let other_words = test.is_some_and(|test| !same(test));
    if other_words && results > 0 && !body.reset {
        return Err(Error::conflict("results_exist", "Changing the words erases the results so far"));
    }
    // Practice stays: it is the student's own.
    const SAVE: &str = "WITH erased AS (
            DELETE FROM test_attempts x USING group_tests t
            WHERE $8 AND t.assignment_id = $2 AND x.test_id = t.id AND x.kind = 'test'
        )
        INSERT INTO group_tests (id, assignment_id, word_ids, excluded_word_ids, question_count, pass_percent, minutes)
        VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (assignment_id) DO UPDATE SET word_ids = excluded.word_ids,
            excluded_word_ids = excluded.excluded_word_ids, question_count = excluded.question_count,
            pass_percent = excluded.pass_percent, minutes = excluded.minutes";
    let (pass_percent, minutes) = (body.pass_percent.0 as i16, body.minutes.0 as i16);
    let params: [slovar_kit::db::Param<'_>; 8] = [
        &Uuid::new_v4(),
        &given.assignment_id,
        &Jsonb(&words),
        &Jsonb(&excluded),
        &count,
        &pass_percent,
        &minutes,
        &other_words,
    ];
    cx.db.run(SAVE, &params).await?;
    setup(cx, path).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    open: bool,
}

/// Closing only stops new starts: anyone mid-test keeps the time they were given. Opening a closed
/// test gives everyone a new attempt, those who passed included (ADR 0048).
async fn open(cx: Cx, Path((group_id, deck_id)): Path<(Uuid, String)>, Body(body): Body<Open>) -> Result<Json<Detail>> {
    let (group, given) = together!(membership(&cx.db, &cx.user, group_id), given(&cx.db, group_id, &deck_id))?;
    let given = given.ok_or_else(not_given)?;
    allowed(&group.role, Action::ManageTests)?;
    let test = given.test.ok_or_else(|| Error::missing("test_not_found", "Set the test up first"))?;
    const SQL: &str =
        "UPDATE group_tests SET is_open = $2, opening = opening + ($2 AND NOT is_open)::int WHERE id = $1";
    cx.db.run(SQL, &[&test.id, &body.open]).await?;
    detail(&cx, group_id, deck_id).await.map(Json)
}
