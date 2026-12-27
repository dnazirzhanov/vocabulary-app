//! The coach for one learner (ADR 0071): their goal, this week against it, the study time they
//! promised, today, and the one change the weekly look back proposes. The rules are in
//! `slovar_core::coach`; everything is read in one trip.

use super::{Learner, hhmm, memory, minute_of, open_to, record};
use crate::promise::{self, Time, Weekdays};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slovar_core::coach::{
    self as rules, Block, Feasibility, Goal, GoalKind, Preference, Proposal, Skill, Status, StudyTime, Target, Week,
};
use slovar_core::days::{local_date, plus, week_of};
use slovar_core::promise::{Days, Promise, mask_of, weekdays_of};
use slovar_kit::input::{Int, Path, Text};
use slovar_kit::{App, At, Body, Cx, Error, Result, record, together};
use std::collections::BTreeMap;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/mentor/goal", get(old_goal).put(set_old_goal))
        .route("/api/mentor/coach", get(show))
        .route("/api/mentor/coach/goal", put(set_goal))
        .route("/api/mentor/coach/study-times", get(times))
        .route("/api/mentor/coach/commitment", put(promise_time))
        .route("/api/mentor/coach/today", put(set_today).delete(undo_today))
        .route("/api/mentor/coach/day-type", put(set_day_type))
        .route("/api/mentor/coach/adjustments/{id}", post(decide))
        .route("/api/mentor/events", post(started))
}

pub const DEFAULT_MINUTES: i64 = 20;
const HABIT_DAYS: i64 = 28;

// --- what the learner really did ---

/// When and how long the learner studied. Lengths that aren't recorded are assumed; a lesson left
/// open counts for no more than 45 minutes.
pub struct Activity(Vec<Session>);

struct Session {
    at: Timestamp,
    day: Date,
    minute: i64,
    minutes: i64,
}

impl Activity {
    pub async fn since(who: Learner<'_>, since: At) -> Result<Self> {
        const SQL: &str = "
            SELECT started_at, least(45, greatest(1, extract(epoch FROM completed_at - started_at) / 60))::float8
            FROM learning_sessions WHERE user_id = $1 AND completed_at IS NOT NULL AND started_at >= $2
            UNION ALL SELECT created_at, coalesce(nullif(time_spent_seconds, 0), 900)::float8 / 60
            FROM writing_submissions WHERE user_id = $1 AND created_at >= $2
            UNION ALL SELECT completed_at, 5 FROM speaking_sessions
            WHERE user_id = $1 AND status = 'done' AND completed_at >= $2
            UNION ALL SELECT min(sent_at), 7 FROM reading_answers
            WHERE user_id = $1 AND sent_at >= $2 GROUP BY reading_ref";
        let rows = who.db.rows(SQL, &[&who.user.id, &since]).await?;
        let session = |row: &slovar_kit::db::Row| {
            let at: Timestamp = row.try_get(0)?;
            let minutes = row.try_get::<_, f64>(1)?.round_ties_even() as i64;
            Ok(Session { at, day: local_date(at, who.zone), minute: minute_of(at, who.zone), minutes })
        };
        rows.iter().map(session).collect::<Result<_>>().map(Self)
    }

    /// Minutes by day; a day not here had none.
    pub fn minutes(&self) -> BTreeMap<Date, i64> {
        let mut days = BTreeMap::new();
        for session in &self.0 {
            *days.entry(session.day).or_default() += session.minutes;
        }
        days
    }

    fn first_start(&self, day: Date) -> Option<i64> {
        self.0.iter().filter(|session| session.day == day).map(|session| session.minute).min()
    }
}

// --- the calendar ---

/// A date's blocks in order (ADR 0074): the repeating ones not skipped that day, and its one-offs.
#[derive(Clone, Serialize)]
pub struct DayBlock {
    #[serde(skip)]
    pub id: Uuid,
    pub title: String,
    pub kind: String,
    pub start_minute: i16,
    pub end_minute: i16,
    #[serde(skip)]
    pub repeats: bool,
}

pub async fn blocks_on(who: Learner<'_>, day: Date) -> Result<Vec<DayBlock>> {
    const SQL: &str = "SELECT id, title, kind, start_minute, end_minute, on_date IS NULL FROM schedule_events e
        WHERE user_id = $1 AND (on_date = $2 OR on_date IS NULL AND weekdays & $3 <> 0
            AND NOT EXISTS (SELECT 1 FROM schedule_skips s WHERE s.event_id = e.id AND s.date = $2))
        ORDER BY start_minute";
    let mask = crate::schedule::weekday_mask(day);
    let block = |row: &slovar_kit::db::Row| {
        Ok(DayBlock {
            id: row.try_get(0)?,
            title: row.try_get(1)?,
            kind: row.try_get(2)?,
            start_minute: row.try_get(3)?,
            end_minute: row.try_get(4)?,
            repeats: row.try_get(5)?,
        })
    };
    who.db.rows(SQL, &[&who.user.id, &day, &mask]).await?.iter().map(block).collect()
}

record! {
    /// What was said about a date: its kind (ADR 0076), and today's change of plan (ADR 0074).
    #[derive(Clone, Default)]
    pub struct Said { pub day_type: Option<String>, pub mode: Option<String>, pub start_minute: Option<i16> }
}

async fn said_since(who: Learner<'_>, first: Date) -> Result<BTreeMap<Date, Said>> {
    const SQL: &str = "SELECT date, t.type AS day_type, o.mode, o.start_minute
        FROM (SELECT date, type FROM mentor_day_types WHERE user_id = $1 AND date >= $2) t
        FULL JOIN (SELECT date, mode, start_minute FROM mentor_day_overrides WHERE user_id = $1 AND date >= $2) o
        USING (date)";
    let rows = who.db.rows(SQL, &[&who.user.id, &first]).await?;
    rows.iter().map(|row| Ok((row.try_get(0)?, slovar_kit::db::Record::read(row)?))).collect()
}

pub async fn said_on(who: Learner<'_>, day: Date) -> Result<Said> {
    Ok(said_since(who, day).await?.remove(&day).unwrap_or_default())
}

// --- the goal ---

record! {
    #[derive(Clone, Serialize)]
    pub struct GoalOut {
        pub kind: String,
        pub target: Option<String>,
        pub deadline: Option<Date>,
        why: Option<String>,
        start_level: Option<String>,
    }
}

record! {
    /// What the older screens keep on the learner.
    pub struct Kept { pub mentor_goal: Option<String>, pub mentor_daily_minutes: Option<i32> }
}

pub async fn kept(who: Learner<'_>) -> Result<Kept> {
    const SQL: &str = "SELECT mentor_goal, mentor_daily_minutes::int4 AS mentor_daily_minutes FROM users WHERE id = $1";
    who.db.first(SQL, &[&who.user.id]).await?.ok_or_else(|| Error::internal("no such learner"))
}

/// The level of the highest course deck the learner has started, as the deck names it.
pub async fn deck_level(who: Learner<'_>) -> Result<Option<String>> {
    const SQL: &str = "SELECT d.level FROM decks d WHERE d.kind = 'course' AND d.level IS NOT NULL AND EXISTS (
            SELECT 1 FROM deck_words w JOIN user_word_progress p ON p.word_id = w.word_id AND p.user_id = $1
            WHERE w.deck_id = d.id)
        ORDER BY d.level_order DESC LIMIT 1";
    Ok(who.db.column::<String>(SQL, &[&who.user.id]).await?.into_iter().next())
}

pub async fn course_level(who: Learner<'_>) -> Result<Option<&'static str>> {
    Ok(deck_level(who).await?.as_deref().and_then(rules::first_level))
}

// --- the coach, put together ---

/// The study time promised; `pending_from`: it takes effect tomorrow, after a change.
#[derive(Serialize)]
pub struct Commitment {
    weekdays: Vec<i16>,
    pub start_minute: Option<i16>,
    pub minutes: Option<i16>,
    pending_from: Option<Date>,
}

impl Commitment {
    fn of(promise: &Promise, today: Date) -> Self {
        let tomorrow = plus(today, 1);
        let (time, mask) = (promise.time_on(tomorrow), promise.mask_on(tomorrow));
        let changes = time != promise.time_on(today) || mask != promise.mask_on(today);
        let (start_minute, minutes) = time.unzip();
        Self { weekdays: weekdays_of(mask), start_minute, minutes, pending_from: changes.then_some(tomorrow) }
    }

    pub fn days(&self) -> i64 {
        self.weekdays.len().max(1) as i64
    }
}

record! {
    #[derive(Serialize)]
    struct Adjustment { id: Uuid, kind: String, evidence: Value, proposal: Value }
}

/// Today against the promise (ADR 0074): what was chosen when it didn't work, whether it is done,
/// and whether yesterday's promise was missed (never twice in a row).
#[derive(Serialize)]
pub struct Today {
    pub override_mode: Option<String>,
    pub override_start: Option<i16>,
    studied: bool,
    promised: bool,
    missed_yesterday: bool,
    pub day_type: Option<String>,
    /// Whose «today» this is, so a device never applies yesterday's choice (ADR 0080).
    day: Date,
    study_start: Option<i16>,
    study_minutes: Option<i16>,
}

#[derive(Serialize)]
pub struct Coach {
    pub goal: Option<GoalOut>,
    pub feasibility: Option<Feasibility>,
    week_start: Date,
    pub targets: Vec<Target>,
    pub behind: Vec<Skill>,
    pub promised: [bool; 7],
    pub studied: [bool; 7],
    pub commitment: Commitment,
    adjustment: Option<Adjustment>,
    pub today: Today,
}

/// What was done this week, in the units of the targets.
async fn done(who: Learner<'_>, week: [Date; 7]) -> Result<[i64; 4]> {
    const SQL: &str = "SELECT
        (SELECT count(DISTINCT word_id) FROM review_attempts
            WHERE user_id = $1 AND NOT was_review AND answered_at >= $2 AND answered_at < $3),
        (SELECT count(DISTINCT reading_ref) FROM reading_answers WHERE user_id = $1 AND sent_at >= $2 AND sent_at < $3),
        (SELECT count(*) FROM writing_submissions WHERE user_id = $1 AND created_at >= $2 AND created_at < $3),
        (SELECT count(*) FROM speaking_sessions
            WHERE user_id = $1 AND status = 'done' AND completed_at >= $2 AND completed_at < $3)";
    let (from, until) = (who.midnight(week[0]), who.midnight(plus(week[6], 1)));
    let row = who.db.one(SQL, &[&who.user.id, &from, &until]).await?;
    Ok([row.try_get(0)?, row.try_get(1)?, row.try_get(2)?, row.try_get(3)?])
}

pub async fn state(who: Learner<'_>) -> Result<Coach> {
    const GOAL: &str = "SELECT kind, target, deadline, why, start_level FROM mentor_goals
        WHERE user_id = $1 AND ended_at IS NULL";
    const DECIDED: &str = "SELECT id, kind, evidence, proposal, status = 'proposed' AS open FROM mentor_adjustments
        WHERE user_id = $1 AND week_start = $2";
    let (db, me, today) = (who.db, who.user.id, who.today());
    let week = week_of(today);
    let before = plus(week[0], -7);
    let since = who.midnight(before);
    let ids = [me];
    let ((promise, studied, activity, said), (goal, kept, done, decided)) = together!(
        async {
            together!(
                promise::of(db, who.user),
                promise::days(db, &ids, since.0, Some(who.zone)),
                Activity::since(who, since),
                said_since(who, before),
            )
        },
        async {
            together!(db.first::<GoalOut>(GOAL, &[&me]), kept(who), done(who, week), db.opt(DECIDED, &[&me, &week[0]]),)
        },
    )?;
    let finished: Days = studied.into_values().next().unwrap_or_default();
    let minutes = activity.minutes();
    let studied_on = |day: Date| minutes.contains_key(&day) || finished.get(&day).is_some_and(|day| day.finished);

    let commitment = Commitment::of(&promise, today);
    let a_day = i64::from(commitment.minutes.unwrap_or(0));
    let own = i64::from(kept.mentor_daily_minutes.unwrap_or(0));
    let a_day = [a_day, own].into_iter().find(|minutes| *minutes > 0).unwrap_or(DEFAULT_MINUTES);
    // The goal's kind may come from the older screens, without the rest.
    let kind = goal.as_ref().map_or(kept.mentor_goal.as_deref(), |goal| Some(&goal.kind)).and_then(GoalKind::of);
    let whole = kind.map(|kind| Goal {
        kind,
        target: goal.as_ref().and_then(|goal| goal.target.as_deref()),
        deadline: goal.as_ref().and_then(|goal| goal.deadline),
        start_level: goal.as_ref().and_then(|goal| goal.start_level.as_deref()),
    });
    let feasibility = whole.map(|goal| rules::feasibility(&goal, a_day, commitment.days(), today));
    let targets = kind.map_or(Vec::new(), |kind| rules::weekly_targets(kind, a_day * commitment.days(), done));
    let weekday = f64::from(today.weekday().to_monday_zero_offset());
    let week_share = (weekday + who.minute() as f64 / 1440.0) / 7.0;

    let adjustment = match decided {
        Some(row) if row.try_get("open")? => Some(slovar_kit::db::Record::read(&row)?),
        Some(_) => None,
        None => {
            let status = feasibility.as_ref().map_or(Status::Open, |seen| seen.status);
            look_back(who, &promise, &activity, status, week[0]).await?
        }
    };
    let yesterday = plus(today, -1);
    let sick = |day: Date| said.get(&day).and_then(|said| said.day_type.as_deref()) == Some("sick");
    let now = said.get(&today).cloned().unwrap_or_default();
    let promised = promise.promised(today);
    let (study_start, study_minutes) = promise.time_on(today).filter(|_| promised).unzip();
    Ok(Coach {
        behind: rules::most_behind(&targets, week_share),
        goal,
        feasibility,
        week_start: week[0],
        targets,
        promised: week.map(|day| promise.promised(day)),
        studied: week.map(studied_on),
        commitment,
        adjustment,
        today: Today {
            override_mode: now.mode,
            override_start: now.start_minute,
            studied: studied_on(today),
            promised,
            // Only once a study time was promised for that day: a new learner has missed nothing.
            missed_yesterday: promise.promised(yesterday)
                && promise.time_on(yesterday).is_some()
                && !sick(yesterday)
                && !studied_on(yesterday),
            day_type: now.day_type,
            day: today,
            study_start,
            study_minutes,
        },
    })
}

/// This week's change: proposed once, from last week, and kept with what was decided.
async fn look_back(
    who: Learner<'_>,
    promise: &Promise,
    activity: &Activity,
    goal: Status,
    week_start: Date,
) -> Result<Option<Adjustment>> {
    let last_week = week_of(plus(week_start, -7));
    // Nothing promised at a time, or not for the whole week: too little to judge from.
    let (Some((start, minutes)), Some(_)) = (promise.time_on(last_week[6]), promise.time_on(last_week[0])) else {
        return Ok(None);
    };
    let studied = activity.minutes();
    let promised: Vec<Date> =
        last_week.into_iter().filter(|day| promise.promised(*day) && promise.time_on(*day).is_some()).collect();
    let days: Vec<Date> = last_week.into_iter().filter(|day| studied.contains_key(day)).collect();
    let week = Week {
        promised: promised.len(),
        kept: promised.iter().filter(|day| studied.get(day).is_some_and(|minutes| *minutes > 0)).count(),
        starts: days.iter().filter_map(|day| activity.first_start(*day)).collect(),
        minutes_studied: days.iter().map(|day| studied[day]).collect(),
        start: start.into(),
        minutes: minutes.into(),
        days: weekdays_of(promise.mask_on(last_week[6])).len() as i64,
        goal,
    };
    let Some(proposal) = rules::look_back(&week) else { return Ok(None) };
    let (kind, minutes, days, start) = match proposal {
        Proposal::EasierMinutes(minutes) => ("easier_minutes", Some(minutes), None, None),
        Proposal::FewerDays(days) => ("fewer_days", None, Some(days), None),
        Proposal::MoveTime(start) => ("move_time", None, None, Some(start)),
        Proposal::MoreMinutes(minutes) => ("more_minutes", Some(minutes), None, None),
        Proposal::Behind => ("behind", None, None, None),
    };
    let usual = |values: &[i64]| rules::median(values).map(|median| median.round_ties_even() as i64);
    let evidence = json!({
        "promised": week.promised, "kept": week.kept, "usual_start": usual(&week.starts),
        "usual_minutes": usual(&week.minutes_studied), "start": week.start, "minutes": week.minutes,
    });
    let proposal = json!({"minutes": minutes, "days": days, "start": start});
    const SQL: &str = "INSERT INTO mentor_adjustments
            (id, user_id, week_start, kind, evidence, proposal, status, created_at)
        VALUES ($1, $2, $3, $4, $5, $6, 'proposed', $7) ON CONFLICT DO NOTHING";
    let id = Uuid::new_v4();
    who.db.run(SQL, &[&id, &who.user.id, &week_start, &kind, &evidence, &proposal, &At(who.now)]).await?;
    Ok(Some(Adjustment { id, kind: kind.into(), evidence, proposal }))
}

async fn show(cx: Cx) -> Result<Json<Coach>> {
    open_to(&cx)?;
    Ok(Json(state(Learner::of(&cx)).await?))
}

// --- changing it ---

#[derive(Serialize)]
struct OldGoal {
    goal: Option<String>,
    daily_minutes: Option<i32>,
}

async fn old_goal(cx: Cx) -> Result<Json<OldGoal>> {
    open_to(&cx)?;
    let kept = kept(Learner::of(&cx)).await?;
    Ok(Json(OldGoal { goal: kept.mentor_goal, daily_minutes: kept.mentor_daily_minutes }))
}

#[derive(Deserialize)]
struct OldGoalIn {
    #[serde(default)]
    goal: Text<0, 200>,
    daily_minutes: Option<i32>,
}

async fn set_old_goal(cx: Cx, Body(body): Body<OldGoalIn>) -> Result<Json<OldGoal>> {
    open_to(&cx)?;
    let goal = Some(body.goal.into_inner()).filter(|goal| !goal.is_empty());
    const SQL: &str = "UPDATE users SET mentor_goal = $2, mentor_daily_minutes = $3::int4 WHERE id = $1";
    cx.db.run(SQL, &[&cx.user.id, &goal, &body.daily_minutes]).await?;
    Ok(Json(OldGoal { goal, daily_minutes: body.daily_minutes }))
}

#[derive(Deserialize)]
enum Level {
    A1,
    A2,
    B1,
    B2,
    C1,
    C2,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GoalIn {
    kind: GoalKind,
    target: Option<Text<0, 8>>,
    deadline: Option<Date>,
    why: Option<Text<0, 300>>,
    start_level: Option<Level>,
}

/// A new goal; the one before it ends, and stays as history.
async fn set_goal(cx: Cx, Body(goal): Body<GoalIn>) -> Result<Json<Coach>> {
    const NEW: &str = "INSERT INTO mentor_goals (id, user_id, kind, target, deadline, why, start_level, created_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";
    open_to(&cx)?;
    let who = Learner::of(&cx);
    let level = match goal.start_level {
        Some(level) => Some(match level {
            Level::A1 => "A1",
            Level::A2 => "A2",
            Level::B1 => "B1",
            Level::B2 => "B2",
            Level::C1 => "C1",
            Level::C2 => "C2",
        }),
        None => course_level(who).await?,
    };
    let (me, now, kind, id) = (cx.user.id, At(cx.now), goal.kind.code(), Uuid::new_v4());
    let (target, why) = (goal.target.as_deref(), goal.why.as_deref());
    let deadline = goal.deadline.map(|day| day.to_string()).unwrap_or_default();
    let note = json!({"kind": kind, "target": target, "deadline": deadline});
    cx.db.begin();
    // In this order: only one goal may be open.
    cx.db.run("UPDATE mentor_goals SET ended_at = $2 WHERE user_id = $1 AND ended_at IS NULL", &[&me, &now]).await?;
    together!(
        cx.db.run(NEW, &[&id, &me, &kind, &target, &goal.deadline, &why, &level, &now]),
        // The older screens read the goal's kind from here.
        cx.db.run("UPDATE users SET mentor_goal = $2 WHERE id = $1", &[&me, &kind]),
        memory::note(who, "goal_set", &note),
    )?;
    cx.db.commit().await?;
    Ok(Json(state(who).await?))
}

#[derive(Serialize)]
pub struct StudyTimeOut {
    weekdays: Vec<i16>,
    pub start_minute: i64,
    minutes: i64,
    reasons: Vec<&'static str>,
    kept: usize,
    tried: usize,
}

/// Good times to study: free, near when the learner already studies, and where promises were kept.
pub async fn study_times(
    who: Learner<'_>,
    weekdays: i16,
    minutes: i64,
    preference: Option<Preference>,
) -> Result<Vec<StudyTimeOut>> {
    const WEEK: &str = "SELECT weekdays, start_minute::int8, end_minute::int8 FROM schedule_events
        WHERE user_id = $1 AND on_date IS NULL";
    let today = who.today();
    let first = plus(today, -HABIT_DAYS);
    let since = who.midnight(first);
    let (blocks, activity, promise, said) = together!(
        who.db.rows(WEEK, &[&who.user.id]),
        Activity::since(who, since),
        promise::of(who.db, who.user),
        said_since(who, first),
    )?;
    let blocks = blocks
        .iter()
        .map(|row| Ok(Block { weekdays: row.try_get(0)?, start: row.try_get(1)?, end: row.try_get(2)? }))
        .collect::<Result<Vec<_>>>()?;
    let recent = who.now - jiff::SignedDuration::from_hours(24 * HABIT_DAYS);
    let habit: Vec<i64> = activity.0.iter().filter(|s| s.at >= recent).map(|session| session.minute).collect();
    // Each recent promised day (ADR 0076): the start promised, and whether anything was studied.
    // Sick days and days skipped on purpose prove nothing; nor does today, which isn't over.
    let studied = activity.minutes();
    let excused = |day: &Date| {
        said.get(day).is_some_and(|s| s.day_type.as_deref() == Some("sick") || s.mode.as_deref() == Some("skip"))
    };
    let record: Vec<(i64, bool)> = (1..=HABIT_DAYS)
        .map(|back| plus(today, -back))
        .filter(|day| promise.promised(*day) && !excused(day))
        .filter_map(|day| Some((promise.time_on(day)?.0.into(), studied.contains_key(&day))))
        .collect();
    let options = rules::study_times(&blocks, weekdays, minutes, &habit, preference, &record);
    let shown = |option: StudyTime| StudyTimeOut {
        weekdays: weekdays_of(weekdays),
        start_minute: option.start,
        minutes,
        reasons: option.reasons,
        kept: option.kept,
        tried: option.tried,
    };
    Ok(options.into_iter().map(shown).collect())
}

/// `weekdays` comes once for each day, which a plain query struct can't take.
async fn times(cx: Cx, uri: axum::http::Uri) -> Result<Json<Vec<StudyTimeOut>>> {
    open_to(&cx)?;
    let refused = |field: &str| Error::invalid("invalid_request", format!("Invalid fields: {field}"));
    let (mut minutes, mut weekdays, mut preference) = (None, Vec::new(), None);
    for pair in uri.query().unwrap_or_default().split('&') {
        match pair.split_once('=') {
            Some(("minutes", value)) => minutes = value.parse::<i64>().ok(),
            Some(("weekdays", value)) => weekdays.push(value.parse::<i64>().map_err(|_| refused("weekdays"))?),
            Some(("preference", value)) => {
                preference = Some(serde_json::from_value(value.into()).map_err(|_| refused("preference"))?);
            }
            _ => {}
        }
    }
    let minutes = minutes.filter(|minutes| (5..=180).contains(minutes)).ok_or_else(|| refused("minutes"))?;
    if weekdays.is_empty() || weekdays.len() > 7 {
        return Err(refused("weekdays"));
    }
    if weekdays.iter().any(|day| !(0..=6).contains(day)) {
        return Err(Error::invalid("bad_weekdays", "Weekdays are 0 (Monday) to 6 (Sunday)"));
    }
    Ok(Json(study_times(Learner::of(&cx), mask_of(&weekdays), minutes, preference).await?))
}

/// The promise (ADR 0039) with its study time: these days, at this time, this long, from tomorrow.
/// The caller has begun and commits.
async fn commit(cx: &mut Cx, weekdays: i16, start: i16, minutes: i16) -> Result<()> {
    let today = cx.today();
    promise::set_weekdays(&cx.db, &mut cx.user, weekdays, today, Time::Set(Some((start, minutes)))).await?;
    let days: String = weekdays_of(weekdays).iter().map(i16::to_string).collect();
    let note = json!({"days": days, "start": hhmm(start.into()), "minutes": minutes});
    const SQL: &str = "UPDATE users SET mentor_daily_minutes = $2::int4 WHERE id = $1";
    let daily = i32::from(minutes);
    together!(cx.db.run(SQL, &[&cx.user.id, &daily]), memory::note(Learner::of(cx), "time_promised", &note))?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitmentIn {
    weekdays: Weekdays,
    start_minute: Int<0, 1439>,
    minutes: Int<5, 180>,
}

async fn promise_time(mut cx: Cx, Body(body): Body<CommitmentIn>) -> Result<Json<Coach>> {
    open_to(&cx)?;
    cx.db.begin();
    commit(&mut cx, body.weekdays.0, body.start_minute.0 as i16, body.minutes.0 as i16).await?;
    cx.db.commit().await?;
    Ok(Json(state(Learner::of(&cx)).await?))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Five minutes.
    Minimum,
    Moved,
    Skip,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodayIn {
    mode: Mode,
    start_minute: Option<Int<0, 1439>>,
}

/// When today doesn't work (ADR 0074): the minimum, a later time, or tomorrow as usual.
async fn set_today(cx: Cx, Body(body): Body<TodayIn>) -> Result<Json<Coach>> {
    const SQL: &str = "INSERT INTO mentor_day_overrides (user_id, date, mode, start_minute, created_at)
        VALUES ($1, $2, $3, $4, $5) ON CONFLICT (user_id, date) DO UPDATE
        SET mode = excluded.mode, start_minute = excluded.start_minute, created_at = excluded.created_at";
    open_to(&cx)?;
    let mode = match body.mode {
        Mode::Minimum => "minimum",
        Mode::Moved if body.start_minute.is_none() => {
            return Err(Error::invalid("start_required", "A moved plan needs its new time"));
        }
        Mode::Moved => "moved",
        Mode::Skip => "skip",
    };
    let who = Learner::of(&cx);
    let start = body.start_minute.map(|minute| minute.0 as i16);
    let (today, now, note) = (who.today(), At(cx.now), json!({"mode": mode}));
    cx.db.begin();
    together!(cx.db.run(SQL, &[&cx.user.id, &today, &mode, &start, &now]), memory::note(who, "today_changed", &note),)?;
    cx.db.commit().await?;
    Ok(Json(state(who).await?))
}

async fn undo_today(cx: Cx) -> Result<Json<Coach>> {
    open_to(&cx)?;
    let who = Learner::of(&cx);
    let (today, note) = (who.today(), json!({"mode": null}));
    cx.db.begin();
    together!(
        cx.db.run("DELETE FROM mentor_day_overrides WHERE user_id = $1 AND date = $2", &[&cx.user.id, &today]),
        memory::note(who, "today_restored", &note),
    )?;
    cx.db.commit().await?;
    Ok(Json(state(who).await?))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum DayType {
    Study,
    Light,
    Weekend,
    Sick,
    Exam,
}

impl DayType {
    fn code(self) -> &'static str {
        match self {
            Self::Study => "study",
            Self::Light => "light",
            Self::Weekend => "weekend",
            Self::Sick => "sick",
            Self::Exam => "exam",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DayTypeIn {
    /// `null` clears it, but it must be said.
    #[serde(rename = "type", deserialize_with = "Option::deserialize")]
    kind: Option<DayType>,
}

/// What kind of day today is (ADR 0076): it sets how much the plan asks.
async fn set_day_type(cx: Cx, Body(body): Body<DayTypeIn>) -> Result<Json<Coach>> {
    const SET: &str = "INSERT INTO mentor_day_types (user_id, date, type, created_at) VALUES ($1, $2, $3, $4)
        ON CONFLICT (user_id, date) DO UPDATE SET type = excluded.type, created_at = excluded.created_at";
    open_to(&cx)?;
    let who = Learner::of(&cx);
    let today = who.today();
    cx.db.begin();
    match body.kind {
        Some(kind) => cx.db.run(SET, &[&cx.user.id, &today, &kind.code(), &At(cx.now)]).await?,
        None => {
            cx.db.run("DELETE FROM mentor_day_types WHERE user_id = $1 AND date = $2", &[&cx.user.id, &today]).await?
        }
    };
    memory::note(who, "day_type", &json!({"type": body.kind})).await?;
    cx.db.commit().await?;
    Ok(Json(state(who).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionIn {
    accept: bool,
}

/// The learner's answer to a proposed change. Accepted, it changes the promise from tomorrow.
async fn decide(mut cx: Cx, Path(id): Path<Uuid>, Body(body): Body<DecisionIn>) -> Result<Json<Coach>> {
    const SQL: &str = "WITH mine AS (SELECT id, kind, proposal, status FROM mentor_adjustments
            WHERE id = $1 AND user_id = $2 FOR UPDATE),
        answered AS (UPDATE mentor_adjustments a SET status = $3, decided_at = $4 FROM mine
            WHERE a.id = mine.id AND mine.status = 'proposed')
        SELECT kind, proposal, status = 'proposed' FROM mine";
    open_to(&cx)?;
    let status = if body.accept { "accepted" } else { "dismissed" };
    cx.db.begin();
    let row = cx.db.opt(SQL, &[&id, &cx.user.id, &status, &At(cx.now)]).await?;
    let row = row.ok_or_else(|| Error::missing("not_found", "No such adjustment"))?;
    if row.try_get(2)? {
        let (kind, proposal): (String, Value) = (row.try_get(0)?, row.try_get(1)?);
        let mut note = json!({"kind": kind});
        for key in ["minutes", "days", "start"] {
            note[key] = proposal[key].clone();
        }
        memory::note(Learner::of(&cx), &format!("adjustment_{status}"), &note).await?;
        if body.accept && kind != "behind" {
            let promise = promise::of(&cx.db, &cx.user).await?;
            let tomorrow = plus(cx.today(), 1);
            let mut days = promise.mask_on(tomorrow);
            let (start, minutes) = promise.time_on(tomorrow).unwrap_or((18 * 60, DEFAULT_MINUTES as i16));
            if kind == "fewer_days" && days.count_ones() > 1 {
                days &= !(1 << (15 - days.leading_zeros())); // the week's last promised day goes
            }
            let new = |key: &str| proposal[key].as_i64().filter(|value| *value > 0).map(|value| value as i16);
            commit(&mut cx, days, new("start").unwrap_or(start), new("minutes").unwrap_or(minutes)).await?;
        }
    }
    cx.db.commit().await?;
    Ok(Json(state(Learner::of(&cx)).await?))
}

// --- measurement ---

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventIn {
    #[allow(dead_code)] // The only event the app sends; anything else is refused by this field.
    name: Tapped,
    kind: Section,
    r#where: Place,
}

#[derive(Deserialize)]
enum Tapped {
    #[serde(rename = "start_tapped")]
    Start,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Vocab,
    Spelling,
    Reading,
    Writing,
    Speaking,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Place {
    Home,
    Chat,
    Panel,
}

/// «Начать» tapped (ADR 0078).
async fn started(cx: Cx, Body(event): Body<EventIn>) -> Result<StatusCode> {
    open_to(&cx)?;
    record(&cx, "start_tapped", &json!({"kind": event.kind, "where": event.r#where})).await?;
    Ok(StatusCode::NO_CONTENT)
}
