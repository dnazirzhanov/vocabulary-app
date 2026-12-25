//! New words a day in each deck, and the suggestion of another pace (ADR 0010, 0028).

use super::shelf::{Shelf, introduction, visible, words_left};
use axum::Json;
use axum::Router;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use slovar_core::days;
use slovar_core::pace::{self as rules, Change, Recall};
use slovar_core::rounded;
use slovar_kit::auth::User;
use slovar_kit::input::{Int, Path, Query, Text};
use slovar_kit::{App, At, Body, Cx, Db, Result, together};
use std::collections::HashSet;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/me/pace", get(show))
        .route("/api/me/pace/dismiss", post(dismiss))
        .route("/api/decks/{deck_id}/pace", put(set))
        .route("/api/decks/{deck_id}/pace/extra", post(add_extra))
}

const RECALL_DAYS: i64 = 30;

pub fn target_of(user: &User) -> i64 {
    user.daily_target_words.map_or(rules::DEFAULT_TARGET, i64::from)
}

#[derive(Serialize)]
pub struct PaceOut {
    deck_id: String,
    target: i64,
    effective_target: i64,
    ramp_week: Option<i64>,
    new_words_today: i64,
    remaining_today: i64,
    next_lesson_size: i64,
    bonus: bool,
    blocked_by_reviews: bool,
    due_count: i64,
    review_debt_limit: i64,
    seconds_per_exercise: f64,
    suggestion: Option<SuggestionOut>,
    course: bool,
    deadline: Option<Date>,
    deadline_share: i64,
    extra_today: i64,
}

#[derive(Serialize)]
struct SuggestionOut {
    kind: Change,
    value: i64,
    reason: &'static str,
    achieved_per_day: Option<f64>,
    recall_percent: Option<i64>,
}

/// Reviews of the last month after a delay: not first showings, learning steps or practice.
pub async fn recall(cx: &Cx) -> Result<Recall> {
    const SQL: &str = "SELECT count(*) FILTER (WHERE r.rating <> 1), count(*)
        FROM review_attempts r JOIN learning_sessions s ON s.id = r.session_id
        WHERE r.user_id = $1 AND r.exercise_type = 'card' AND r.was_review AND s.kind = 'study' AND r.answered_at >= $2";
    let since = At(days_ago(cx, RECALL_DAYS));
    let row = cx.db.one(SQL, &[&cx.user.id, &since]).await?;
    Ok(Recall { recalled: row.try_get(0)?, reviewed: row.try_get(1)? })
}

fn days_ago(cx: &Cx, days: i64) -> jiff::Timestamp {
    cx.now - jiff::SignedDuration::from_hours(24 * days)
}

pub async fn view(cx: &Cx, deck_id: &str) -> Result<Json<PaceOut>> {
    let today = cx.today();
    let since = At(days::midnight(days::plus(today, -rules::HISTORY_DAYS), &cx.zone));
    let quiet_since = At(days_ago(cx, rules::DISMISS_QUIET_DAYS));
    let zone = zone_name(cx);
    let (shelf, left, recall, history, gaps, quiet) = together!(
        Shelf::load(&cx.db, &cx.settings, &cx.user, cx.now, &cx.zone),
        words_left(&cx.db, &cx.settings, &cx.user),
        recall(cx),
        cx.db.rows(HISTORY, &[&cx.user.id, &since, &zone]),
        cx.db.column::<f64>(GAPS, &[&cx.user.id, &since]),
        cx.db.column::<String>(
            "SELECT kind FROM pace_dismissals WHERE user_id = $1 AND dismissed_at > $2",
            &[&cx.user.id, &quiet_since]
        ),
    )?;
    let deck = shelf.deck(deck_id)?;
    let plan = shelf.plan(deck);
    let history = history.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?))).collect::<Result<Vec<_>>>()?;
    let quiet: HashSet<Change> =
        quiet.iter().map(|kind| if kind == "lower" { Change::Lower } else { Change::Raise }).collect();
    // Only the course's pace is suggested, and only while it has new words left: a deck's own
    // words are the learner's to plan.
    let suggestion = (deck.is_course() && left > 0)
        .then(|| {
            let ramping = plan.ramp_week.is_some();
            rules::suggest(plan.target, &history, today, recall, plan.blocked_by_reviews, ramping, &quiet)
        })
        .flatten();
    Ok(Json(PaceOut {
        deck_id: deck.id.clone(),
        target: plan.target,
        effective_target: plan.goal,
        ramp_week: plan.ramp_week,
        new_words_today: plan.new_today,
        remaining_today: plan.remaining,
        next_lesson_size: plan.next_lesson_size,
        bonus: plan.bonus,
        blocked_by_reviews: plan.blocked_by_reviews,
        due_count: plan.due,
        review_debt_limit: plan.debt_limit,
        seconds_per_exercise: rules::seconds_per_exercise(&gaps),
        suggestion: suggestion.map(|found| SuggestionOut {
            kind: found.change,
            value: found.value,
            reason: found.reason,
            achieved_per_day: found.achieved_per_day.map(|words| rounded(words, 1)),
            recall_percent: found.recall.map(|recall| (recall * 100.0).round_ties_even() as i64),
        }),
        course: deck.is_course(),
        deadline: plan.deadline,
        deadline_share: plan.deadline_share,
        extra_today: plan.extra,
    }))
}

/// The zone's name for PostgreSQL, which counts days in it.
pub fn zone_name(cx: &Cx) -> String {
    cx.zone.iana_name().unwrap_or("UTC").to_owned()
}

#[derive(Deserialize)]
struct Which {
    deck_id: Text<0, 64>,
}

async fn show(cx: Cx, Query(which): Query<Which>) -> Result<Json<PaceOut>> {
    view(&cx, &which.deck_id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dismissed {
    kind: Change,
}

/// The same kind of suggestion stays quiet for a week.
async fn dismiss(cx: Cx, Body(body): Body<Dismissed>) -> Result<StatusCode> {
    const SQL: &str = "INSERT INTO pace_dismissals (user_id, kind, dismissed_at) VALUES ($1, $2, $3)
        ON CONFLICT (user_id, kind) DO UPDATE SET dismissed_at = excluded.dismissed_at";
    cx.db.run(SQL, &[&cx.user.id, &body.kind.name(), &At(cx.now)]).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeckPace {
    daily_new: Int<1, 100>,
}

/// New words a day in this deck; a level of the course sets the whole course's.
async fn set(mut cx: Cx, Path(deck_id): Path<Text<0, 64>>, Body(body): Body<DeckPace>) -> Result<Json<PaceOut>> {
    let deck = visible(&cx.db, &cx.settings, &cx.user, &deck_id).await?;
    let daily = body.daily_new.0 as i16;
    if deck.kind == "course" {
        cx.db.run("UPDATE users SET daily_target_words = $2 WHERE id = $1", &[&cx.user.id, &daily]).await?;
        cx.user.daily_target_words = Some(daily);
    } else {
        const SQL: &str = "INSERT INTO deck_paces (user_id, deck_id, daily_new) VALUES ($1, $2, $3)
            ON CONFLICT (user_id, deck_id) DO UPDATE SET daily_new = excluded.daily_new";
        cx.db.run(SQL, &[&cx.user.id, &deck.id, &daily]).await?;
    }
    view(&cx, &deck.id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extra {
    words: Int<1, 100>,
}

/// More new words in this deck, today only.
async fn add_extra(cx: Cx, Path(deck_id): Path<Text<0, 64>>, Body(body): Body<Extra>) -> Result<Json<PaceOut>> {
    let deck = visible(&cx.db, &cx.settings, &cx.user, &deck_id).await?;
    extend(&cx.db, &cx.user, &deck.id, body.words.0, cx.today()).await?;
    view(&cx, &deck.id).await
}

/// Extra words for one day; a second time the same day adds to the first. A day older than the
/// one kept changes nothing: a device's late «Ещё N слов» never takes away a later day's.
pub async fn extend(db: &Db, user: &User, deck_id: &str, words: i64, day: Date) -> Result<()> {
    const SQL: &str = "INSERT INTO deck_paces AS p (user_id, deck_id, extra_day, extra_words) VALUES ($1, $2, $3, $4)
        ON CONFLICT (user_id, deck_id) DO UPDATE SET extra_day = excluded.extra_day,
            extra_words = least($5, CASE WHEN p.extra_day = excluded.extra_day THEN coalesce(p.extra_words, 0) ELSE 0 END
                + excluded.extra_words)
        WHERE p.extra_day IS NULL OR p.extra_day <= excluded.extra_day";
    let most = rules::MAX_EXTRA as i32;
    db.run(SQL, &[&user.id, &deck_id, &day, &(words as i16), &most]).await?;
    Ok(())
}

const HISTORY: &str = concat!(
    "SELECT (r.answered_at AT TIME ZONE $3::text)::date AS day, count(*) FROM review_attempts r
    WHERE r.user_id = $1 AND r.answered_at >= $2 AND ",
    introduction!(),
    " GROUP BY 1"
);

/// Seconds between flashcards of one lesson; building a word takes longer and is timed apart.
const GAPS: &str = "SELECT gap FROM (
        SELECT extract(epoch FROM answered_at - lag(answered_at) OVER (PARTITION BY session_id ORDER BY answered_at))::float8 AS gap
        FROM review_attempts WHERE user_id = $1 AND answered_at >= $2 AND exercise_type = 'card') gaps
    WHERE gap IS NOT NULL";
