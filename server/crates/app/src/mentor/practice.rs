//! What the learner practised, from the app's own records, so the mentor can say exactly what was
//! done, when, and what was started but not finished.

use super::Learner;
use crate::bank;
use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Value, json};
use slovar_core::days::{local_date, plus};
use slovar_kit::{Result, together};

/// A lesson longer than this was most likely left open: count no more.
const LESSON_CAP: i64 = 60;

pub struct Practice {
    pub day: Date,
    at: Timestamp,
    end: Option<Timestamp>,
    what: &'static str,
    title: String,
    minutes: Option<i64>,
    pub finished: bool,
    detail: String,
}

fn minutes(from: Timestamp, to: Timestamp) -> i64 {
    (to.duration_since(from).as_secs_f64() / 60.0).round_ties_even() as i64
}

/// Everything practised on the days from `first` to `last`, in the order it happened.
pub async fn between(who: Learner<'_>, first: Date, last: Date) -> Result<Vec<Practice>> {
    const LESSONS: &str = "SELECT s.kind = 'spelling', coalesce(d.title, ''), s.started_at, s.completed_at
        FROM learning_sessions s LEFT JOIN decks d ON d.id = s.deck_id
        WHERE s.user_id = $1 AND (s.completed_at >= $2 AND s.completed_at < $3
            OR s.completed_at IS NULL AND s.set_aside_at IS NULL AND s.started_at >= $2 AND s.started_at < $3)";
    const ESSAYS: &str = "SELECT created_at, question_id, time_spent_seconds, status = 'done' FROM writing_submissions
        WHERE user_id = $1 AND created_at >= $2 AND created_at < $3";
    const SPOKEN: &str = "SELECT started_at, completed_at, exercise_type FROM speaking_sessions
        WHERE user_id = $1 AND status = 'done' AND completed_at >= $2 AND completed_at < $3";
    const READ: &str = "SELECT reading_ref, min(sent_at), max(sent_at), count(*) FROM reading_answers
        WHERE user_id = $1 AND sent_at >= $2 AND sent_at < $3 GROUP BY reading_ref, (sent_at AT TIME ZONE $4::text)::date";
    let (db, me) = (who.db, &who.user.id);
    let (from, until, zone) = (who.midnight(first), who.midnight(plus(last, 1)), who.zone_name());
    let (lessons, essays, spoken, read) = together!(
        db.rows(LESSONS, &[me, &from, &until]),
        db.rows(ESSAYS, &[me, &from, &until]),
        db.rows(SPOKEN, &[me, &from, &until]),
        db.rows(READ, &[me, &from, &until, &zone]),
    )?;
    let day = |moment: Timestamp| local_date(moment, who.zone);
    let mut found = Vec::new();
    for row in &lessons {
        let (at, done): (Timestamp, Option<Timestamp>) = (row.try_get(2)?, row.try_get(3)?);
        found.push(Practice {
            day: day(done.unwrap_or(at)),
            at,
            end: done,
            what: if row.try_get(0)? { "Spelling" } else { "Words" },
            title: row.try_get(1)?,
            minutes: done.map(|done| minutes(at, done).clamp(1, LESSON_CAP)),
            finished: done.is_some(),
            detail: String::new(),
        });
    }
    for row in &essays {
        let (at, spent): (Timestamp, Option<i32>) = (row.try_get(0)?, row.try_get(2)?);
        found.push(Practice {
            day: day(at),
            at,
            end: None,
            what: "Writing",
            title: bank::writing(row.try_get(1)?).map(|question| question.title.clone()).unwrap_or_default(),
            minutes: spent.filter(|spent| *spent > 0).map(|spent| (f64::from(spent) / 60.0).round_ties_even() as i64),
            finished: true,
            detail: if row.try_get(3)? { "checked" } else { "sent" }.into(),
        });
    }
    for row in &spoken {
        let (at, done): (Timestamp, Timestamp) = (row.try_get(0)?, row.try_get(1)?);
        found.push(Practice {
            day: day(done),
            at,
            end: Some(done),
            what: "Speaking",
            title: row.try_get(2)?,
            minutes: Some(minutes(at, done).max(1)),
            finished: true,
            detail: String::new(),
        });
    }
    for row in &read {
        let (reference, at, last): (String, Timestamp, Timestamp) = (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
        found.push(Practice {
            day: day(at),
            at,
            end: Some(last).filter(|last| last.duration_since(at).as_secs() > 60),
            what: "Reading",
            title: bank::LIBRARY.get(&reference).map_or(reference, |article| article.title.clone()),
            minutes: None,
            finished: true,
            detail: format!("{} answers", row.try_get::<_, i64>(3)?),
        });
    }
    found.sort_by_key(|practice| practice.at);
    Ok(found)
}

impl Practice {
    fn when(&self, who: Learner<'_>) -> String {
        let time = |moment: Timestamp| who.zone.to_datetime(moment).strftime("%H:%M").to_string();
        let end = self.end.map(|end| format!("–{}", time(end))).unwrap_or_default();
        format!("{}{end}", time(self.at))
    }

    /// As a lookup tells it.
    pub fn told(&self, who: Learner<'_>) -> Value {
        let mut told = json!({
            "time": self.when(who),
            "what": self.what,
            "title": (!self.title.is_empty()).then_some(&self.title),
            "minutes": self.minutes,
            "finished": self.finished,
        });
        if !self.detail.is_empty() {
            told["detail"] = self.detail.as_str().into();
        }
        told
    }
}

/// Today's practice for the prompt, a line each.
pub fn lines(who: Learner<'_>, log: &[Practice]) -> String {
    if log.is_empty() {
        return "Practice today so far: nothing yet (the app's records are complete).\n".into();
    }
    let mut lines =
        String::from("Practice today so far (the app's own records, complete: what isn't here wasn't done today):\n");
    for practice in log {
        let title = if practice.title.is_empty() { String::new() } else { format!(" «{}»", practice.title) };
        let spent = practice.minutes.map(|minutes| format!("{minutes} min"));
        let detail = Some(practice.detail.clone()).filter(|detail| !detail.is_empty());
        let facts: Vec<String> = spent.into_iter().chain(detail).collect();
        let facts = if facts.is_empty() { String::new() } else { format!(" ({})", facts.join(", ")) };
        let state = if practice.finished { "finished" } else { "started, NOT finished" };
        lines += &format!("  - {} {}{title}{facts}: {state}\n", practice.when(who), practice.what);
    }
    lines
}
