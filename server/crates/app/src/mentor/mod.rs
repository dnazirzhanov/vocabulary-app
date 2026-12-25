//! The coach (ADR 0071–0083): a goal, a study time that fits the learner's week, and a chat that
//! can look things up and change the calendar. Hidden from learners since 24 November 2026
//! (`MENTOR_TAB`); open to `MENTOR_TESTERS`.
//!
//! `coach` is the plan and its rules in the database, `memory` what the mentor knows, `chat` the
//! conversation with the model (`prompt`, `tools`, `lookups`), `metrics` whether any of it works.

mod chat;
mod coach;
mod demo;
mod lookups;
mod markup;
mod memory;
pub mod metrics;
mod practice;
mod prompt;
mod tools;

use axum::Router;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;
use slovar_core::days;
use slovar_kit::auth::User;
use slovar_kit::settings::listed;
use slovar_kit::{App, At, Cx, Db, Error, Result};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().merge(coach::routes()).merge(memory::routes()).merge(chat::routes())
}

fn open_to(cx: &Cx) -> Result<()> {
    if listed(&cx.settings.mentor_testers, &cx.user.auth_subject) {
        return Ok(());
    }
    Err(Error::new(403, "not_a_mentor_tester", "Mentor chat is not available for this account"))
}

/// One learner at one moment on their own clock: a request's, or one the metrics look at.
#[derive(Clone, Copy)]
pub struct Learner<'a> {
    db: &'a Db,
    user: &'a User,
    now: Timestamp,
    zone: &'a TimeZone,
}

impl<'a> Learner<'a> {
    fn of(cx: &'a Cx) -> Self {
        Self { db: &cx.db, user: &cx.user, now: cx.now, zone: &cx.zone }
    }

    fn today(&self) -> Date {
        days::local_date(self.now, self.zone)
    }

    /// Minutes since midnight now.
    fn minute(&self) -> i64 {
        minute_of(self.now, self.zone)
    }

    fn zone_name(&self) -> &str {
        self.zone.iana_name().unwrap_or("UTC")
    }

    fn midnight(&self, day: Date) -> At {
        At(days::midnight(day, self.zone))
    }
}

fn minute_of(moment: Timestamp, zone: &TimeZone) -> i64 {
    let local = zone.to_datetime(moment);
    i64::from(local.hour()) * 60 + i64::from(local.minute())
}

/// Minutes from midnight as the model reads them: `HH:MM`.
fn hhmm(minute: i64) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// What measurement needs that the timeline doesn't hold (ADR 0078).
async fn record(cx: &Cx, name: &str, props: &Value) -> Result<()> {
    const SQL: &str = "INSERT INTO mentor_events (id, user_id, at, name, props) VALUES ($1, $2, $3, $4, $5)";
    cx.db.run(SQL, &[&Uuid::new_v4(), &cx.user.id, &At(cx.now), &name, props]).await?;
    Ok(())
}
