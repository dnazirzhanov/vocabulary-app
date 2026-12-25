//! Whether the mentor works (ADR 0078), week by week, from what is already recorded: the learner's
//! timeline, the mentor's events, the promise and the practice itself. Weeks run Monday to Sunday
//! in UTC; each learner's days are their own.

use super::Learner;
use super::coach::Activity;
use crate::promise;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::Serialize;
use serde_json::Value;
use slovar_core::days::{local_date, midnight, plus, week_of};
use slovar_kit::auth::User;
use slovar_kit::{At, Db, Result, together};
use std::collections::BTreeMap;

#[derive(Serialize)]
struct Retention {
    eligible: i64,
    retained: i64,
}

#[derive(Serialize)]
pub struct Week {
    week_start: Date,
    mentor_users: usize,
    /// Promised days so far, and those with any practice.
    promised_days: usize,
    kept_days: usize,
    minutes_per_user: Option<f64>,
    /// «Начать» taps, and those followed by finished practice within 90 minutes.
    starts: i64,
    starts_finished: i64,
    answers: i64,
    first_ms_median: Option<i64>,
    total_ms_median: Option<i64>,
    /// How much of the prompt the model's cache served.
    cache_share: Option<f64>,
    rescues: Value,
    facts_saved: i64,
    /// Learners whose first use fell in this week, and who practised again 7–13 and 30–36 days
    /// later, of those for whom these days have passed.
    new_users: i64,
    d7: Retention,
    d30: Retention,
}

/// The last weeks, oldest first, this one (so far) last.
pub async fn weekly(db: &Db, now: Timestamp, weeks: i64) -> Result<Vec<Week>> {
    let this_monday = week_of(local_date(now, &TimeZone::UTC))[0];
    let mut told = Vec::new();
    for back in (0..weeks.clamp(1, 26)).rev() {
        told.push(week(db, plus(this_monday, -7 * back), now).await?);
    }
    Ok(told)
}

async fn week(db: &Db, monday: Date, now: Timestamp) -> Result<Week> {
    const USERS: &str = "SELECT * FROM users WHERE id IN (
            SELECT user_id FROM mentor_events WHERE at >= $1 AND at < $2
            UNION SELECT user_id FROM mentor_timeline WHERE at >= $1 AND at < $2)";
    const STARTS: &str = "SELECT count(*), count(*) FILTER (WHERE EXISTS (
                SELECT FROM learning_sessions p WHERE p.user_id = e.user_id
                    AND p.completed_at >= e.at AND p.completed_at < e.at + interval '90 minutes'
                UNION ALL SELECT FROM writing_submissions p WHERE p.user_id = e.user_id
                    AND p.created_at >= e.at AND p.created_at < e.at + interval '90 minutes'
                UNION ALL SELECT FROM speaking_sessions p WHERE p.user_id = e.user_id AND p.status = 'done'
                    AND p.completed_at >= e.at AND p.completed_at < e.at + interval '90 minutes'
                UNION ALL SELECT FROM reading_answers p WHERE p.user_id = e.user_id
                    AND p.sent_at >= e.at AND p.sent_at < e.at + interval '90 minutes'))
        FROM mentor_events e WHERE name = 'start_tapped' AND at >= $1 AND at < $2";
    const ANSWERS: &str = "SELECT count(*),
            percentile_cont(0.5) WITHIN GROUP (ORDER BY coalesce((props->>'first_ms')::float8, 0)) FILTER (WHERE real),
            percentile_cont(0.5) WITHIN GROUP (ORDER BY coalesce((props->>'total_ms')::float8, 0)) FILTER (WHERE real),
            (sum((props->>'cached_tokens')::float8) FILTER (WHERE real)
                / nullif(sum((props->>'prompt_tokens')::float8) FILTER (WHERE real), 0))::float8
        FROM (SELECT props, NOT coalesce((props->>'demo')::bool, false) AS real FROM mentor_events
            WHERE name = 'chat_message' AND at >= $1 AND at < $2) answers";
    const REST: &str = "SELECT
        (SELECT coalesce(jsonb_object_agg(mode, n), '{}'::jsonb) FROM (
            SELECT coalesce(note->>'mode', 'None') AS mode, count(*) AS n FROM mentor_timeline
            WHERE kind = 'today_changed' AND at >= $1 AND at < $2 GROUP BY 1) chosen),
        (SELECT count(*) FROM learner_facts WHERE source = 'chat' AND created_at >= $1 AND created_at < $2)";
    const NEW: &str = "WITH firsts AS (
            SELECT user_id, min(at) AS at FROM (SELECT user_id, at FROM mentor_events
                UNION ALL SELECT user_id, at FROM mentor_timeline) used
            GROUP BY user_id HAVING min(at) >= $1 AND min(at) < $2),
        looked AS (
            SELECT days, EXISTS (
                SELECT FROM learning_sessions p WHERE p.user_id = f.user_id
                    AND p.completed_at >= f.at + days AND p.completed_at < f.at + days + interval '7 days'
                UNION ALL SELECT FROM writing_submissions p WHERE p.user_id = f.user_id
                    AND p.created_at >= f.at + days AND p.created_at < f.at + days + interval '7 days'
                UNION ALL SELECT FROM speaking_sessions p WHERE p.user_id = f.user_id AND p.status = 'done'
                    AND p.completed_at >= f.at + days AND p.completed_at < f.at + days + interval '7 days'
                UNION ALL SELECT FROM reading_answers p WHERE p.user_id = f.user_id
                    AND p.sent_at >= f.at + days AND p.sent_at < f.at + days + interval '7 days') AS back
            FROM firsts f, (VALUES (interval '7 days'), (interval '30 days')) v (days)
            WHERE f.at + days + interval '7 days' <= $3)
        SELECT (SELECT count(*) FROM firsts),
            count(*) FILTER (WHERE days = '7 days'), count(*) FILTER (WHERE days = '7 days' AND back),
            count(*) FILTER (WHERE days = '30 days'), count(*) FILTER (WHERE days = '30 days' AND back)
        FROM looked";
    let (start, end, now_at) =
        (At(midnight(monday, &TimeZone::UTC)), At(midnight(plus(monday, 7), &TimeZone::UTC)), At(now));
    let (users, starts, answers, rest, new) = together!(
        db.rows(USERS, &[&start, &end]),
        db.one(STARTS, &[&start, &end]),
        db.one(ANSWERS, &[&start, &end]),
        db.one(REST, &[&start, &end]),
        db.one(NEW, &[&start, &end, &now_at]),
    )?;
    let (mut promised_days, mut kept_days, mut minutes) = (0, 0, 0);
    for user in users.iter().map(User::from_row) {
        let zone = user.zone();
        let who = Learner { db, user: &user, now, zone: &zone };
        let (promised, kept, spent) = promise_week(who, monday).await?;
        promised_days += promised;
        kept_days += kept;
        minutes += spent;
    }
    let whole = |n: usize| answers.try_get::<_, Option<f64>>(n).map(|ms| ms.map(|ms| ms.round_ties_even() as i64));
    let share: Option<f64> = answers.try_get(3)?;
    Ok(Week {
        week_start: monday,
        mentor_users: users.len(),
        promised_days,
        kept_days,
        minutes_per_user: (!users.is_empty())
            .then(|| (minutes as f64 / users.len() as f64 * 10.0).round_ties_even() / 10.0),
        starts: starts.try_get(0)?,
        starts_finished: starts.try_get(1)?,
        answers: answers.try_get(0)?,
        first_ms_median: whole(1)?,
        total_ms_median: whole(2)?,
        cache_share: share.map(|share| (share * 1000.0).round_ties_even() / 1000.0),
        rescues: rest.try_get(0)?,
        facts_saved: rest.try_get(1)?,
        new_users: new.try_get(0)?,
        d7: Retention { eligible: new.try_get(1)?, retained: new.try_get(2)? },
        d30: Retention { eligible: new.try_get(3)?, retained: new.try_get(4)? },
    })
}

/// Promised days so far, those kept, and the minutes of practice in one learner's week.
async fn promise_week(who: Learner<'_>, monday: Date) -> Result<(usize, usize, i64)> {
    let since = who.midnight(monday);
    let ids = [who.user.id];
    let (promise, studied, activity) = together!(
        promise::of(who.db, who.user),
        promise::days(who.db, &ids, since.0, Some(who.zone)),
        Activity::since(who, since),
    )?;
    let studied = studied.into_values().next().unwrap_or_default();
    let minutes: BTreeMap<Date, i64> = activity.minutes();
    let spent = |day: &Date| minutes.get(day).copied().unwrap_or(0);
    let days = week_of(monday);
    let promised = days.iter().filter(|day| **day <= who.today() && promise.promised(**day));
    let kept = promised.clone().filter(|day| spent(day) > 0 || studied.get(day).is_some_and(|day| day.finished));
    Ok((promised.count(), kept.count(), days.iter().map(spent).sum()))
}
