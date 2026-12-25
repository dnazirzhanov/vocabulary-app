//! The promise in the database, and changing it (ADR 0039, 0071). The rules are in
//! `slovar_core::promise`.

use axum::routing::put;
use axum::{Json, Router};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use slovar_core::days;
use slovar_core::promise::{BASELINE, Change, Days, MAX_PAUSE_DAYS, Promise, Studied, mask_of, preset, weekdays_of};
use slovar_kit::auth::User;
use slovar_kit::input::Int;
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, together};
use std::collections::HashMap;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().route("/api/me/promise", put(change)).route("/api/me/promise/pause", put(pause).delete(end_pause))
}

/// How far back days are read: enough for any streak shown.
pub const HISTORY_DAYS: i64 = 366;

pub async fn load(db: &Db, learners: &[(Uuid, i16)]) -> Result<HashMap<Uuid, Promise>> {
    let ids: Vec<Uuid> = learners.iter().map(|(id, _)| *id).collect();
    let (changes, pauses) = together!(
        db.rows(
            "SELECT user_id, effective_from, weekdays, start_minute, minutes FROM promise_changes
            WHERE user_id = ANY($1) ORDER BY effective_from",
            &[&ids],
        ),
        db.rows("SELECT user_id, from_date, until_date FROM promise_pauses WHERE user_id = ANY($1)", &[&ids]),
    )?;
    let new = |(id, default_days): &(Uuid, i16)| (*id, Promise { default_days: *default_days, ..Promise::default() });
    let mut promises: HashMap<Uuid, Promise> = learners.iter().map(new).collect();
    for row in &changes {
        if let Some(promise) = promises.get_mut(&row.try_get(0)?) {
            let (start, minutes): (Option<i16>, Option<i16>) = (row.try_get(3)?, row.try_get(4)?);
            promise.changes.push(Change { from: row.try_get(1)?, weekdays: row.try_get(2)?, time: start.zip(minutes) });
        }
    }
    for row in &pauses {
        if let Some(promise) = promises.get_mut(&row.try_get(0)?) {
            promise.pause = Some((row.try_get(1)?, row.try_get(2)?));
        }
    }
    Ok(promises)
}

pub async fn of(db: &Db, user: &User) -> Result<Promise> {
    let found = load(db, &[(user.id, user.study_days_per_week)]).await?.remove(&user.id);
    Ok(found.unwrap_or_default())
}

/// Every day with answers since `since`, per learner: local to `zone`, or to each learner's own
/// (a group's board).
pub async fn days(
    db: &Db,
    learners: &[Uuid],
    since: Timestamp,
    zone: Option<&TimeZone>,
) -> Result<HashMap<Uuid, Days>> {
    const ANSWERED: &str =
        "SELECT r.user_id, (r.answered_at AT TIME ZONE coalesce($3::text, u.time_zone, 'UTC'))::date,
            count(*), bool_or(s.completed_at IS NOT NULL)
        FROM review_attempts r JOIN learning_sessions s ON s.id = r.session_id JOIN users u ON u.id = r.user_id
        WHERE r.user_id = ANY($1) AND r.answered_at >= $2 GROUP BY 1, 2";
    // Days whose answers are gone (ADR 0044), added to any left of the same day.
    const KEPT: &str =
        "SELECT user_id, day, answers::int8, finished FROM study_day_totals WHERE user_id = ANY($1) AND day >= $2";
    let name = zone.map(|zone| zone.iana_name().unwrap_or("UTC"));
    let first = days::local_date(since, zone.unwrap_or(&TimeZone::UTC));
    let at = At(since);
    let (answered, kept) = together!(db.rows(ANSWERED, &[&learners, &at, &name]), db.rows(KEPT, &[&learners, &first]))?;
    let mut found: HashMap<Uuid, Days> = learners.iter().map(|id| (*id, Days::new())).collect();
    for row in answered.iter().chain(&kept) {
        let day: &mut Studied = found.entry(row.try_get(0)?).or_default().entry(row.try_get(1)?).or_default();
        day.answers += row.try_get::<_, i64>(2)?;
        day.finished |= row.try_get::<_, bool>(3)?;
    }
    Ok(found)
}

#[derive(Serialize)]
pub struct PromiseOut {
    weekdays: Vec<i16>,
    /// A change waiting for its day.
    pending: Option<Pending>,
    pause: Option<Pause>,
}

#[derive(Serialize)]
struct Pending {
    effective_from: Date,
    weekdays: Vec<i16>,
}

#[derive(Serialize)]
struct Pause {
    from_date: Date,
    until_date: Date,
}

pub fn shown(promise: &Promise, today: Date) -> PromiseOut {
    let pending = promise.changes.iter().find(|change| change.from > today);
    let pause = promise.pause.filter(|(_, until)| *until >= today);
    PromiseOut {
        weekdays: weekdays_of(promise.mask_on(today)),
        pending: pending.map(|change| Pending { effective_from: change.from, weekdays: weekdays_of(change.weekdays) }),
        pause: pause.map(|(from_date, until_date)| Pause { from_date, until_date }),
    }
}

async fn show(cx: &Cx) -> Result<Json<PromiseOut>> {
    Ok(Json(shown(&of(&cx.db, &cx.user).await?, cx.today())))
}

/// The study time that goes with new weekdays.
pub enum Time {
    /// The one already promised carries on.
    Keep,
    #[expect(dead_code, reason = "«Планы» promises a time, not here yet")]
    Set(Option<(i16, i16)>),
}

/// Promises these weekdays from tomorrow, so today's record can't be edited after the fact. One
/// who has finished nothing yet has no past to protect: at once. The caller commits.
pub async fn set_weekdays(db: &Db, user: &mut User, mask: i16, today: Date, time: Time) -> Result<()> {
    let (promise, started) = together!(
        of(db, user),
        db.value::<bool>(
            "SELECT EXISTS (SELECT 1 FROM learning_sessions WHERE user_id = $1 AND completed_at IS NOT NULL)",
            &[&user.id]
        ),
    )?;
    let tomorrow = days::plus(today, 1);
    let time = match time {
        Time::Keep => promise.time_on(tomorrow),
        Time::Set(time) => time,
    };
    const PUT: &str = "INSERT INTO promise_changes (user_id, effective_from, weekdays, start_minute, minutes)
        VALUES ($1, $2, $3, $4, $5) ON CONFLICT (user_id, effective_from) DO UPDATE
        SET weekdays = excluded.weekdays, start_minute = excluded.start_minute, minutes = excluded.minutes";
    let none: Option<i16> = None;
    let (start, minutes) = time.unzip();
    if !started {
        db.run("DELETE FROM promise_changes WHERE user_id = $1", &[&user.id]).await?;
        db.run(PUT, &[&user.id, &BASELINE, &mask, &none, &none]).await?;
        if time.is_some() {
            // From today: a week before the time was promised is never looked back on (ADR 0071).
            db.run(PUT, &[&user.id, &today, &mask, &start, &minutes]).await?;
        }
    } else {
        if promise.changes.is_empty() {
            // What was in force, so the past still reads as it was.
            db.run(PUT, &[&user.id, &BASELINE, &preset(user.study_days_per_week), &none, &none]).await?;
        }
        db.run(PUT, &[&user.id, &tomorrow, &mask, &start, &minutes]).await?;
    }
    user.study_days_per_week = weekdays_of(mask).len() as i16;
    db.run("UPDATE users SET study_days_per_week = $2 WHERE id = $1", &[&user.id, &user.study_days_per_week]).await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromiseIn {
    weekdays: Weekdays,
}

/// One to seven different days, 0 (Monday) to 6.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "Vec<Int<0, 6>>")]
pub struct Weekdays(pub i16);

impl TryFrom<Vec<Int<0, 6>>> for Weekdays {
    type Error = &'static str;
    fn try_from(days: Vec<Int<0, 6>>) -> Result<Self, &'static str> {
        let days: Vec<i64> = days.into_iter().map(|day| day.0).collect();
        let mask = mask_of(&days);
        if days.is_empty() || weekdays_of(mask).len() != days.len() {
            Err("different weekdays")
        } else {
            Ok(Self(mask))
        }
    }
}

async fn change(mut cx: Cx, Body(body): Body<PromiseIn>) -> Result<Json<PromiseOut>> {
    let today = cx.today();
    cx.db.begin();
    set_weekdays(&cx.db, &mut cx.user, body.weekdays.0, today, Time::Keep).await?;
    cx.db.commit().await?;
    show(&cx).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseIn {
    until: Date,
}

/// Pauses the promise from tomorrow until a date, at most 31 days.
async fn pause(cx: Cx, Body(body): Body<PauseIn>) -> Result<Json<PromiseOut>> {
    const SQL: &str = "WITH said AS (
            INSERT INTO mentor_timeline (id, user_id, at, kind, note)
            VALUES ($4, $1, $5, 'paused', jsonb_build_object('until', ($3::date)::text)))
        INSERT INTO promise_pauses (user_id, from_date, until_date) VALUES ($1, $2, $3)
        ON CONFLICT (user_id) DO UPDATE SET from_date = excluded.from_date, until_date = excluded.until_date";
    let today = cx.today();
    let start = days::plus(today, 1);
    if body.until < start || body.until > days::plus(today, MAX_PAUSE_DAYS) {
        return Err(Error::invalid("pause_range", "A pause starts tomorrow and lasts at most 31 days"));
    }
    cx.db.run(SQL, &[&cx.user.id, &start, &body.until, &Uuid::new_v4(), &At(cx.now)]).await?;
    show(&cx).await
}

/// A pause that hasn't begun is dropped; one under way ends today.
async fn end_pause(cx: Cx) -> Result<Json<PromiseOut>> {
    const SQL: &str = "WITH dropped AS (DELETE FROM promise_pauses WHERE user_id = $1 AND from_date > $2)
        UPDATE promise_pauses SET until_date = least(until_date, $2) WHERE user_id = $1 AND from_date <= $2";
    cx.db.run(SQL, &[&cx.user.id, &cx.today()]).await?;
    show(&cx).await
}
