//! The learner's week: school, work, sport, sleep, and what happens on one day only. The coach
//! plans around it, and changes it when told (`edit`, ADR 0083).

pub mod edit;

use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use edit::Undo;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use slovar_core::days::plus;
use slovar_kit::input::{Int, Path, Text};
use slovar_kit::settings::listed;
use slovar_kit::{App, At, Body, Cx, Error, Result, record};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/mentor/schedule", get(list).post(create))
        .route("/api/mentor/schedule/undo", post(undo))
        .route("/api/mentor/schedule/{id}", put(change).delete(remove))
        .route("/api/mentor/schedule/{id}/skips", post(skip))
        .route("/api/mentor/schedule/{id}/skips/{day}", delete(unskip))
}

fn open_to(cx: &Cx) -> Result<()> {
    if listed(&cx.settings.mentor_testers, &cx.user.auth_subject) {
        return Ok(());
    }
    Err(Error::new(403, "not_a_mentor_tester", "The schedule is not available for this account"))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    School,
    Work,
    Sport,
    Chore,
    Personal,
    Other,
    Rest,
    Play,
    Sleep,
}

impl Kind {
    /// By its code; an unknown one is just something.
    pub fn of(code: &str) -> Self {
        let all =
            [Self::School, Self::Work, Self::Sport, Self::Chore, Self::Personal, Self::Rest, Self::Play, Self::Sleep];
        all.into_iter().find(|kind| kind.code() == code).unwrap_or(Self::Other)
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::School => "school",
            Self::Work => "work",
            Self::Sport => "sport",
            Self::Chore => "chore",
            Self::Personal => "personal",
            Self::Other => "other",
            Self::Rest => "rest",
            Self::Play => "play",
            Self::Sleep => "sleep",
        }
    }
}

/// Local minutes from midnight; weekdays are a bitmask, Monday = 1.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "Sent")]
pub struct Block {
    pub title: Text<1, 80>,
    pub kind: Kind,
    pub weekdays: i16,
    pub start: i16,
    pub end: i16,
    /// On this date only (ADR 0074).
    pub on_date: Option<Date>,
}

#[derive(Deserialize)]
struct Sent {
    title: Text<1, 80>,
    kind: Kind,
    weekdays: Int<1, 127>,
    start_minute: Int<0, 1439>,
    end_minute: Int<1, 1440>,
    #[serde(default)]
    on_date: Option<Date>,
}

impl TryFrom<Sent> for Block {
    type Error = &'static str;
    fn try_from(sent: Sent) -> Result<Self, &'static str> {
        if sent.end_minute.0 <= sent.start_minute.0 {
            return Err("it ends after it starts");
        }
        Ok(Self {
            title: sent.title,
            kind: sent.kind,
            // A one-off repeats on nothing: its weekdays are its date's.
            weekdays: sent.on_date.map_or(sent.weekdays.0 as i16, weekday_mask),
            start: sent.start_minute.0 as i16,
            end: sent.end_minute.0 as i16,
            on_date: sent.on_date,
        })
    }
}

pub fn weekday_mask(day: Date) -> i16 {
    1 << day.weekday().to_monday_zero_offset()
}

record! {
    #[derive(Serialize)]
    struct EventOut {
        id: Uuid,
        title: String,
        kind: String,
        weekdays: i16,
        start_minute: i16,
        end_minute: i16,
        on_date: Option<Date>,
        /// Dates this repeating block isn't happening, from a week ago on.
        skipped: Vec<Date>,
    }
}

#[derive(Serialize)]
struct Events {
    events: Vec<EventOut>,
}

/// Repeating blocks with their skipped dates, and one-off blocks from a week ago on.
async fn list(cx: Cx) -> Result<Json<Events>> {
    const SQL: &str = "SELECT e.id, e.title, e.kind, e.weekdays, e.start_minute, e.end_minute, e.on_date,
            ARRAY(SELECT s.date FROM schedule_skips s WHERE s.event_id = e.id AND s.date >= $2 ORDER BY 1) AS skipped
        FROM schedule_events e WHERE e.user_id = $1 AND (e.on_date IS NULL OR e.on_date >= $2)
        ORDER BY e.start_minute, e.weekdays";
    open_to(&cx)?;
    Ok(Json(Events { events: cx.db.all(SQL, &[&cx.user.id, &plus(cx.today(), -7)]).await? }))
}

fn missing() -> Error {
    Error::missing("event_not_found", "No such schedule event")
}

async fn create(cx: Cx, Body(block): Body<Block>) -> Result<(StatusCode, Json<EventOut>)> {
    const SQL: &str = "INSERT INTO schedule_events
            (id, user_id, title, kind, weekdays, start_minute, end_minute, on_date, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)
        RETURNING *, '{}'::date[] AS skipped";
    open_to(&cx)?;
    let (id, now) = (Uuid::new_v4(), At(cx.now));
    let (title, kind) = (&*block.title, block.kind.code());
    let params: [slovar_kit::db::Param<'_>; 9] =
        [&id, &cx.user.id, &title, &kind, &block.weekdays, &block.start, &block.end, &block.on_date, &now];
    let made = cx.db.first(SQL, &params).await?.ok_or_else(missing)?;
    Ok((StatusCode::CREATED, Json(made)))
}

async fn change(cx: Cx, Path(id): Path<Uuid>, Body(block): Body<Block>) -> Result<Json<EventOut>> {
    const SQL: &str = "UPDATE schedule_events SET title = $3, kind = $4, weekdays = $5, start_minute = $6,
            end_minute = $7, on_date = $8, updated_at = $9
        WHERE id = $1 AND user_id = $2 RETURNING *, '{}'::date[] AS skipped";
    open_to(&cx)?;
    let (title, kind, now) = (&*block.title, block.kind.code(), At(cx.now));
    let params: [slovar_kit::db::Param<'_>; 9] =
        [&id, &cx.user.id, &title, &kind, &block.weekdays, &block.start, &block.end, &block.on_date, &now];
    cx.db.first(SQL, &params).await?.map(Json).ok_or_else(missing)
}

async fn remove(cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    open_to(&cx)?;
    match cx.db.run("DELETE FROM schedule_events WHERE id = $1 AND user_id = $2", &[&id, &cx.user.id]).await? {
        0 => Err(missing()),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}

#[derive(Deserialize)]
struct Skip {
    date: Date,
}

/// «Только в этот день: не будет»: a repeating block off on one date. Twice is harmless.
async fn skip(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<Skip>) -> Result<StatusCode> {
    const SQL: &str = "WITH mine AS (SELECT id, on_date FROM schedule_events WHERE id = $1 AND user_id = $2),
        off AS (INSERT INTO schedule_skips (event_id, date) SELECT id, $3 FROM mine WHERE on_date IS NULL
            ON CONFLICT DO NOTHING)
        SELECT id FROM mine";
    open_to(&cx)?;
    cx.db.opt(SQL, &[&id, &cx.user.id, &body.date]).await?.ok_or_else(missing)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unskip(cx: Cx, Path((id, day)): Path<(Uuid, Date)>) -> Result<StatusCode> {
    const SQL: &str = "WITH mine AS (SELECT id FROM schedule_events WHERE id = $1 AND user_id = $2),
        on_again AS (DELETE FROM schedule_skips s USING mine WHERE s.event_id = mine.id AND s.date = $3)
        SELECT id FROM mine";
    open_to(&cx)?;
    cx.db.opt(SQL, &[&id, &cx.user.id, &day]).await?.ok_or_else(missing)?;
    Ok(StatusCode::NO_CONTENT)
}

/// «Отменить» on a coach's card (ADR 0083): the calendar as it was before that change. Only the
/// learner's own blocks are touched; undoing twice changes nothing more.
async fn undo(cx: Cx, Body(change): Body<Undo>) -> Result<StatusCode> {
    open_to(&cx)?;
    edit::undo(&cx, &change).await?;
    Ok(StatusCode::NO_CONTENT)
}
