//! Changing tasks. For one that repeats, a change is of all the series, of this day and later
//! ones («future»), or of one day.

use super::links::{self, LinkIn};
use super::{Task, TaskOut, task_columns};
use crate::groups::membership;
use crate::groups::rights::{Action, require};
use crate::promise::{self, Time};
use axum::Json;
use axum::http::StatusCode;
use jiff::civil::Date;
use serde::Deserialize;
use slovar_core::days::plus;
use slovar_kit::input::{Int, Path, Query, Text, sent};
use slovar_kit::{At, Body, Cx, Error, Result};
use uuid::Uuid;

/// The time a study task promises when nothing was promised before (ADR 0086).
const STUDY_MINUTES: i16 = 20;
const NOT_THE_TEACHER: &str = "Only the group's teacher sets its tasks";

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Task,
    Study,
}

impl Kind {
    fn code(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Study => "study",
        }
    }
}

#[derive(Deserialize)]
pub struct TaskIn {
    title: Text<1, 200>,
    #[serde(default)]
    notes: Notes,
    due_on: Option<Date>,
    start_minute: Option<Int<0, 1439>>,
    end_minute: Option<Int<1, 1440>>,
    #[serde(default = "zero")]
    repeat_mask: Int<0, 127>,
    #[serde(default = "zero")]
    priority: Int<0, 3>,
    #[serde(default)]
    kind: Kind,
    link: Option<LinkIn>,
}

fn zero<const HIGH: i64>() -> Int<0, HIGH> {
    Int(0)
}

/// Kept as typed, spaces and lines too.
#[derive(Default, Deserialize)]
#[serde(try_from = "String")]
struct Notes(String);

impl TryFrom<String> for Notes {
    type Error = &'static str;
    fn try_from(text: String) -> std::result::Result<Self, &'static str> {
        if text.chars().count() > 2000 || text.contains('\0') { Err("at most 2000") } else { Ok(Self(text)) }
    }
}

/// Only the fields sent change; null clears a date, a time or the material.
#[derive(Deserialize)]
pub struct Patch {
    title: Option<Text<1, 200>>,
    notes: Option<Notes>,
    #[serde(default, deserialize_with = "sent")]
    due_on: Option<Option<Date>>,
    #[serde(default, deserialize_with = "sent")]
    start_minute: Option<Option<Int<0, 1439>>>,
    #[serde(default, deserialize_with = "sent")]
    end_minute: Option<Option<Int<1, 1440>>>,
    repeat_mask: Option<Int<0, 127>>,
    priority: Option<Int<0, 3>>,
    kind: Option<Kind>,
    #[serde(default, deserialize_with = "sent")]
    link: Option<Option<LinkIn>>,
}

fn check_times(task: &Task) -> Result<()> {
    let wrong = task.end_minute.is_some_and(|end| task.start_minute.is_none_or(|start| end <= start));
    if wrong { Err(Error::invalid("bad_end_time", "The end comes after the start, on the same day")) } else { Ok(()) }
}

impl Patch {
    fn apply(self, task: &mut Task, link_title: Option<String>) -> Result<()> {
        fn set<T>(field: &mut T, sent: Option<T>) {
            if let Some(value) = sent {
                *field = value;
            }
        }
        set(&mut task.title, self.title.map(Text::into_inner));
        set(&mut task.notes, self.notes.map(|notes| notes.0));
        set(&mut task.due_on, self.due_on);
        set(&mut task.start_minute, self.start_minute.map(|at| at.map(|at| at.0 as i16)));
        set(&mut task.end_minute, self.end_minute.map(|at| at.map(|at| at.0 as i16)));
        set(&mut task.repeat_mask, self.repeat_mask.map(|mask| mask.0 as i16));
        set(&mut task.priority, self.priority.map(|priority| priority.0 as i16));
        set(&mut task.kind, self.kind.map(|kind| kind.code().to_owned()));
        if let Some(link) = self.link {
            task.link_title = link.as_ref().and(link_title);
            (task.link_kind, task.link_ref) = link.map(LinkIn::into_parts).unzip();
        }
        if task.repeats() && task.due_on.is_none() {
            return Err(Error::invalid("repeat_needs_date", "A repeating task needs a first date"));
        }
        // Clearing the start clears the end with it.
        if task.start_minute.is_none() {
            task.end_minute = None;
        }
        check_times(task)
    }
}

/// Writes a task: a new one, or one changed.
async fn put(cx: &Cx, task: &Task) -> Result<()> {
    const SQL: &str = "INSERT INTO tasks (id, user_id, group_id, created_by, title, notes, due_on, start_minute,
            end_minute, repeat_mask, repeat_until, priority, kind, link_kind, link_ref, link_title, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $17)
        ON CONFLICT (id) DO UPDATE SET title = excluded.title, notes = excluded.notes, due_on = excluded.due_on,
            start_minute = excluded.start_minute, end_minute = excluded.end_minute, repeat_mask = excluded.repeat_mask,
            repeat_until = excluded.repeat_until, priority = excluded.priority, kind = excluded.kind,
            link_kind = excluded.link_kind, link_ref = excluded.link_ref, link_title = excluded.link_title,
            updated_at = excluded.updated_at";
    cx.db
        .run(
            SQL,
            &[
                &task.id,
                &task.user_id,
                &task.group_id,
                &cx.user.id,
                &task.title,
                &task.notes,
                &task.due_on,
                &task.start_minute,
                &task.end_minute,
                &task.repeat_mask,
                &task.repeat_until,
                &task.priority,
                &task.kind,
                &task.link_kind,
                &task.link_ref,
                &task.link_title,
                &At(cx.now),
            ],
        )
        .await?;
    Ok(())
}

/// A learner's own repeating study task is their promise (ADR 0086): its days and time become the
/// promised ones, from tomorrow as any change of the promise, so the group's report, the streaks
/// and the morning reminder follow the planner.
async fn promise_follows(cx: &mut Cx, task: &Task) -> Result<()> {
    if task.user_id != Some(cx.user.id) || !task.is_study() || !task.repeats() {
        return Ok(());
    }
    let today = cx.today();
    let kept = promise::of(&cx.db, &cx.user).await?.time_on(plus(today, 1));
    let minutes = kept.map(|(_, minutes)| minutes).filter(|minutes| *minutes > 0).unwrap_or(STUDY_MINUTES);
    let time = task.start_minute.map(|start| (start, minutes));
    promise::set_weekdays(&cx.db, &mut cx.user, task.repeat_mask, today, Time::Set(time)).await
}

async fn make(mut cx: Cx, body: TaskIn, group: Option<(Uuid, String)>) -> Result<(StatusCode, Json<TaskOut>)> {
    let (group_id, group_name) = group.unzip();
    let number = |at: i64| at as i16;
    let mut task = Task {
        id: Uuid::new_v4(),
        user_id: if group_id.is_some() { None } else { Some(cx.user.id) },
        group_id,
        group_name,
        title: body.title.into_inner(),
        notes: body.notes.0,
        // A repeating task starts today unless told otherwise.
        due_on: body.due_on.or((body.repeat_mask.0 != 0).then(|| cx.today())),
        start_minute: body.start_minute.map(|at| number(at.0)),
        end_minute: body.end_minute.map(|at| number(at.0)),
        repeat_mask: number(body.repeat_mask.0),
        repeat_until: None,
        priority: number(body.priority.0),
        kind: body.kind.code().into(),
        link_kind: None,
        link_ref: None,
        link_title: None,
    };
    check_times(&task)?;
    cx.db.begin();
    if let Some(link) = body.link {
        // The material first: checked, and given to the group.
        task.link_title = Some(links::attach(&cx, task.group_id, &link).await?);
        (task.link_kind, task.link_ref) = Some(link.into_parts()).unzip();
    }
    put(&cx, &task).await?;
    promise_follows(&mut cx, &task).await?;
    cx.db.commit().await?;
    Ok((StatusCode::CREATED, Json((&task).into())))
}

pub async fn create(cx: Cx, Body(body): Body<TaskIn>) -> Result<(StatusCode, Json<TaskOut>)> {
    make(cx, body, None).await
}

/// A task for the whole group: its teacher sets it, each member ticks their own.
pub async fn create_for_group(
    cx: Cx,
    Path(group_id): Path<Uuid>,
    Body(body): Body<TaskIn>,
) -> Result<(StatusCode, Json<TaskOut>)> {
    let me = membership(&cx.db, &cx.user, group_id).await?;
    require(&me.role, Action::ManageTasks, "not_allowed", NOT_THE_TEACHER)?;
    make(cx, body, Some((group_id, me.name))).await
}

/// A task I may mark: mine, or one of a group I'm in; anyone else's looks like none at all. To
/// change it (`edit`), a group's needs its teacher.
async fn find(cx: &Cx, task_id: Uuid, edit: bool) -> Result<Task> {
    const SQL: &str = concat!(
        "SELECT ",
        task_columns!(),
        ", m.role FROM tasks t LEFT JOIN groups g ON g.id = t.group_id
        LEFT JOIN group_members m ON m.group_id = t.group_id AND m.user_id = $2
        WHERE t.id = $1 AND t.deleted_at IS NULL AND (t.user_id = $2 OR m.role IS NOT NULL)"
    );
    let row = cx.db.opt(SQL, &[&task_id, &cx.user.id]).await?;
    let row = row.ok_or_else(|| Error::missing("task_not_found", "No such task"))?;
    if let (true, Some(role)) = (edit, row.try_get::<_, Option<&str>>("role")?) {
        require(role, Action::ManageTasks, "not_allowed", NOT_THE_TEACHER)?;
    }
    slovar_kit::db::Record::read(&row)
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Scope {
    #[default]
    All,
    Future,
    One,
}

#[derive(Deserialize)]
pub struct Which {
    #[serde(default)]
    scope: Scope,
    on: Option<Date>,
}

fn not_that_day() -> Error {
    Error::invalid("not_on_that_day", "The task is not on that day")
}

pub async fn update(
    mut cx: Cx,
    Path(task_id): Path<Uuid>,
    Query(which): Query<Which>,
    Body(patch): Body<Patch>,
) -> Result<Json<TaskOut>> {
    let mut task = find(&cx, task_id, true).await?;
    cx.db.begin();
    let link_title = match &patch.link {
        Some(Some(link)) => Some(links::attach(&cx, task.group_id, link).await?),
        _ => None,
    };
    let from_the_start = |on: Date| task.due_on.is_none_or(|first| on <= first);
    let part = which.on.filter(|on| {
        task.repeats() && (which.scope == Scope::One || which.scope == Scope::Future && !from_the_start(*on))
    });
    let changed = match part {
        None => {
            patch.apply(&mut task, link_title)?;
            put(&cx, &task).await?;
            task
        }
        Some(on) => {
            if !task.falls_on(on) {
                return Err(not_that_day());
            }
            // The changed days become a task of their own.
            let mut copy = Task { id: Uuid::new_v4(), due_on: Some(on), ..task.clone() };
            if which.scope == Scope::One {
                (copy.repeat_mask, copy.repeat_until) = (0, None);
            }
            patch.apply(&mut copy, link_title)?;
            put(&cx, &copy).await?;
            if which.scope == Scope::Future {
                task.repeat_until = Some(plus(on, -1));
                put(&cx, &task).await?;
                // Marks from that day on move with the new series.
                const MOVE: &str = "UPDATE task_marks SET task_id = $2 WHERE task_id = $1 AND \"on\" >= $3";
                cx.db.run(MOVE, &[&task.id, &copy.id, &on]).await?;
            } else {
                set_mark(&cx, task.id, on, "skipped").await?;
            }
            copy
        }
    };
    promise_follows(&mut cx, &changed).await?;
    cx.db.commit().await?;
    Ok(Json((&changed).into()))
}

/// «future» ends the series before `on`; «one» skips it.
pub async fn remove(cx: Cx, Path(task_id): Path<Uuid>, Query(which): Query<Which>) -> Result<StatusCode> {
    let mut task = find(&cx, task_id, true).await?;
    match (which.scope, which.on.filter(|_| task.repeats())) {
        (Scope::One, Some(on)) => set_mark(&cx, task.id, on, "skipped").await?,
        (Scope::Future, Some(on)) if task.due_on.is_some_and(|first| on > first) => {
            task.repeat_until = Some(plus(on, -1));
            put(&cx, &task).await?;
        }
        _ => {
            let sql = "UPDATE tasks SET deleted_at = $2, updated_at = $2 WHERE id = $1";
            cx.db.run(sql, &[&task.id, &At(cx.now)]).await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn set_mark(cx: &Cx, task_id: Uuid, on: Date, state: &str) -> Result<()> {
    const SQL: &str = "INSERT INTO task_marks (id, task_id, user_id, \"on\", state, at) VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (task_id, user_id, \"on\") DO UPDATE SET state = excluded.state, at = excluded.at";
    cx.db.run(SQL, &[&Uuid::new_v4(), &task_id, &cx.user.id, &on, &state, &At(cx.now)]).await?;
    Ok(())
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    #[default]
    Done,
    Skipped,
}

#[derive(Deserialize)]
pub struct MarkIn {
    #[serde(default)]
    state: State,
}

/// Done or skipped for a day. A dated one-off is marked on its date (done early is fine); one with
/// no date, on any. A repeat's day is done on that day or later, never ahead, but may be skipped
/// ahead (ADR 0095). Marking again is harmless.
pub async fn mark(cx: Cx, Path((task_id, on)): Path<(Uuid, Date)>, Body(body): Body<MarkIn>) -> Result<StatusCode> {
    let task = find(&cx, task_id, false).await?;
    if task.repeats() && !task.falls_on(on) {
        return Err(not_that_day());
    }
    let state = match body.state {
        State::Done if task.repeats() && on > cx.today() => {
            return Err(Error::invalid("not_yet", "That day hasn't come yet"));
        }
        State::Done => "done",
        State::Skipped => "skipped",
    };
    set_mark(&cx, task.id, on, state).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A one-off is undone whichever day it was ticked.
pub async fn unmark(cx: Cx, Path((task_id, on)): Path<(Uuid, Date)>) -> Result<StatusCode> {
    let task = find(&cx, task_id, false).await?;
    const SQL: &str = "DELETE FROM task_marks WHERE task_id = $1 AND user_id = $2 AND (\"on\" = $3 OR NOT $4)";
    cx.db.run(SQL, &[&task.id, &cx.user.id, &on, &task.repeats()]).await?;
    Ok(StatusCode::NO_CONTENT)
}
