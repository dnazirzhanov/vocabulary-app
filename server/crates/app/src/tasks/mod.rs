//! «Планы» (ADR 0084): a learner's to-dos, TickTick-style.
//!
//! - A task with a date falls on it; one that repeats falls on its weekdays from its first date
//!   on, until `repeat_until` if an edit ended the series.
//! - A one-off past its date and not done is overdue and stays in view. A repeating task's missed
//!   days are not piled up: each day is its own.
//! - A task with no date waits in «Входящие» until done.
//! - Done and skipped are marks per day; a one-off is done by any done mark. A study task is also
//!   done on a day the learner practised (ADR 0086), and one with material, once it is done (0096).
//!
//! Times are minutes from midnight on the learner's own clock. A group's task (ADR 0085) is set by
//! its teacher and marked by each member for themselves.

pub mod board;
mod change;
pub mod links;

use crate::promise;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use slovar_core::days::{between, local_date, midnight, plus};
use slovar_kit::input::Query;
use slovar_kit::{App, At, Cx, Db, Error, Result, record, together};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/tasks", get(list).post(change::create))
        .route("/api/tasks/{task_id}", patch(change::update).delete(change::remove))
        .route("/api/tasks/{task_id}/marks/{on}", put(change::mark).delete(change::unmark))
        .route("/api/groups/{group_id}/tasks", post(change::create_for_group))
}

record! {
    #[derive(Clone, Debug)]
    pub struct Task {
        pub id: Uuid,
        /// Exactly one of the two: a learner's own task, or a group's.
        pub user_id: Option<Uuid>,
        pub group_id: Option<Uuid>,
        pub group_name: Option<String>,
        pub title: String,
        pub notes: String,
        pub due_on: Option<Date>,
        pub start_minute: Option<i16>,
        pub end_minute: Option<i16>,
        /// Weekdays, Monday = 1; 0: it doesn't repeat.
        pub repeat_mask: i16,
        pub repeat_until: Option<Date>,
        pub priority: i16,
        pub kind: String,
        pub link_kind: Option<String>,
        pub link_ref: Option<String>,
        pub link_title: Option<String>,
    }
}

/// [`Task`]'s columns, of `tasks t` and `groups g`.
macro_rules! task_columns {
    () => {
        "t.id, t.user_id, t.group_id, g.name AS group_name, t.title, t.notes, t.due_on, t.start_minute, t.end_minute,
            t.repeat_mask, t.repeat_until, t.priority, t.kind, t.link_kind, t.link_ref, t.link_title"
    };
}
pub(crate) use task_columns;

impl Task {
    pub fn repeats(&self) -> bool {
        self.repeat_mask != 0
    }

    pub fn is_study(&self) -> bool {
        self.kind == "study"
    }

    /// Whether it is due on a date: its own, or one of its repeat days in its series.
    pub fn falls_on(&self, day: Date) -> bool {
        let Some(first) = self.due_on else { return false };
        if !self.repeats() {
            return first == day;
        }
        let within = day >= first && self.repeat_until.is_none_or(|last| day <= last);
        within && self.repeat_mask >> day.weekday().to_monday_zero_offset() & 1 == 1
    }
}

#[derive(Clone, Serialize)]
pub struct Link {
    kind: String,
    #[serde(rename = "ref")]
    reference: String,
    title: String,
}

#[derive(Clone, Serialize)]
pub struct TaskOut {
    id: Uuid,
    title: String,
    notes: String,
    due_on: Option<Date>,
    start_minute: Option<i16>,
    end_minute: Option<i16>,
    repeat_mask: i16,
    repeat_until: Option<Date>,
    priority: i16,
    kind: String,
    group_id: Option<Uuid>,
    group_name: Option<String>,
    link: Option<Link>,
}

impl From<&Task> for TaskOut {
    fn from(task: &Task) -> Self {
        let link = task.link_kind.clone().zip(task.link_ref.clone());
        Self {
            id: task.id,
            title: task.title.clone(),
            notes: task.notes.clone(),
            due_on: task.due_on,
            start_minute: task.start_minute,
            end_minute: task.end_minute,
            repeat_mask: task.repeat_mask,
            repeat_until: task.repeat_until,
            priority: task.priority,
            kind: task.kind.clone(),
            group_id: task.group_id,
            group_name: task.group_name.clone(),
            link: link.map(|(kind, reference)| Link {
                kind,
                reference,
                title: task.link_title.clone().unwrap_or_default(),
            }),
        }
    }
}

record! {
    pub struct Mark { task_id: Uuid, user_id: Uuid, on: Date, state: String, at: At }
}

impl Mark {
    /// A repeat's day marked done before it began, on the learner's own clock (ADR 0095): no
    /// longer possible, and one made before that doesn't count.
    fn early(&self, task: &Task, zone: &TimeZone) -> bool {
        task.repeats() && self.state == "done" && local_date(self.at.0, zone) < self.on
    }
}

/// A task on a day, or with no date in «Входящие», with how it stands for me.
#[derive(Serialize)]
pub struct Item {
    pub task: TaskOut,
    pub on: Option<Date>,
    pub state: Option<String>,
    pub overdue: bool,
    /// Done by practising or by its material, not ticked.
    pub by_practice: bool,
}

/// What a learner did, beside each task.
#[derive(Default)]
struct Done {
    by_day: HashMap<(Uuid, Date), String>,
    /// One-offs done on any day.
    once: HashSet<Uuid>,
    practised: HashSet<Date>,
    /// The days a task's material was done.
    material: HashMap<Uuid, HashSet<Date>>,
}

/// What «Планы» shows for `[start, end]`: each day's tasks and, when the range takes in today,
/// overdue one-offs and «Входящие».
fn items(tasks: &[Task], done: &Done, start: Date, end: Date, today: Date) -> Vec<Item> {
    let mut found = Vec::new();
    let has_today = (start..=end).contains(&today);
    for task in tasks {
        let material = done.material.get(&task.id);
        let by_material = material.is_some_and(|days| !days.is_empty());
        let by_doing = |day: Date| {
            material.is_some_and(|days| days.contains(&day)) || task.is_study() && done.practised.contains(&day)
        };
        let mut put = |on, state: Option<String>, overdue, by_practice| {
            found.push(Item { task: task.into(), on, state, overdue, by_practice });
        };
        let ticked = done.once.contains(&task.id);
        let finished = || Some("done".to_owned());
        match task.due_on {
            None if has_today => {
                let practice = !ticked && by_material;
                put(None, if ticked || practice { finished() } else { None }, false, practice);
            }
            None => {}
            Some(due_on) if !task.repeats() => {
                // One with material is done once that is done, any day.
                let practice = !ticked && (by_doing(due_on) || by_material);
                let is_done = ticked || practice;
                if (start..=end).contains(&due_on) {
                    let marked = done.by_day.get(&(task.id, due_on)).cloned();
                    put(Some(due_on), if is_done { finished() } else { marked }, !is_done && due_on < today, practice);
                } else if due_on < start && !is_done && has_today {
                    put(Some(due_on), None, true, false);
                }
            }
            Some(first) => {
                let mut day = first.max(start);
                while day <= end {
                    if task.falls_on(day) {
                        let marked = done.by_day.get(&(task.id, day)).cloned();
                        let practice = marked.is_none() && by_doing(day);
                        put(Some(day), if practice { finished() } else { marked }, false, practice);
                    }
                    day = plus(day, 1);
                }
            }
        }
    }
    found
}

/// The days each learner finished a lesson from `since` on; on `zone`'s clock, or each on their own.
async fn practised(
    db: &Db,
    learners: &[Uuid],
    since: Date,
    zone: Option<&TimeZone>,
) -> Result<HashMap<Uuid, HashSet<Date>>> {
    let start = since_anywhere(since, zone);
    let days = promise::days(db, learners, start, zone).await?;
    let finished = |days: slovar_core::promise::Days| {
        days.into_iter().filter(|(_, day)| day.finished).map(|(day, _)| day).collect()
    };
    Ok(days.into_iter().map(|(user, days)| (user, finished(days))).collect())
}

/// When a day starts; for learners on their own clocks, in the zone where it starts first.
fn since_anywhere(day: Date, zone: Option<&TimeZone>) -> Timestamp {
    let first = || TimeZone::fixed(jiff::tz::offset(14));
    midnight(day, &zone.cloned().unwrap_or_else(first))
}

const MOST_DAYS: i64 = 62;

#[derive(Deserialize)]
struct Range {
    start: Option<Date>,
    end: Option<Date>,
}

#[derive(Serialize)]
struct Tasks {
    today: Date,
    items: Vec<Item>,
}

/// From `start` to `end`: today and the next six days unless told.
async fn list(cx: Cx, Query(range): Query<Range>) -> Result<Json<Tasks>> {
    let today = cx.today();
    let start = range.start.unwrap_or(today);
    let end = range.end.unwrap_or_else(|| plus(start, 6));
    Ok(Json(Tasks { today, items: listed(&cx, start, end).await? }))
}

/// My tasks, and my groups' (`$1`).
macro_rules! mine {
    () => {
        "t.deleted_at IS NULL AND (t.user_id = $1
            OR t.group_id IN (SELECT m.group_id FROM group_members m WHERE m.user_id = $1))"
    };
}

pub async fn listed(cx: &Cx, start: Date, end: Date) -> Result<Vec<Item>> {
    if end < start || between(start, end) >= MOST_DAYS {
        return Err(Error::invalid("bad_range", format!("A range is 1 to {MOST_DAYS} days")));
    }
    const TASKS: &str =
        concat!("SELECT ", task_columns!(), " FROM tasks t LEFT JOIN groups g ON g.id = t.group_id WHERE ", mine!());
    const MARKS: &str = concat!(
        "SELECT k.task_id, k.user_id, k.on, k.state, k.at FROM task_marks k JOIN tasks t ON t.id = k.task_id
        WHERE k.user_id = $1 AND ",
        mine!()
    );
    let (tasks, marks) = together!(cx.db.all::<Task>(TASKS, &[&cx.user.id]), cx.db.all::<Mark>(MARKS, &[&cx.user.id]))?;
    let today = cx.today();
    let mut done = Done::default();
    let by_id: HashMap<Uuid, &Task> = tasks.iter().map(|task| (task.id, task)).collect();
    for mark in marks {
        if by_id.get(&mark.task_id).is_some_and(|task| !mark.early(task, &cx.zone)) {
            if mark.state == "done" {
                done.once.insert(mark.task_id);
            }
            done.by_day.insert((mark.task_id, mark.on), mark.state);
        }
    }
    // Overdue one-offs may be older than the range: what was done is looked up from the oldest.
    let oldest = |which: fn(&Task) -> bool| {
        let due = tasks.iter().filter(|task| which(task)).filter_map(|task| task.due_on);
        due.chain([start]).min().unwrap_or(start)
    };
    let me = [cx.user.id];
    let (mut practised, material) = together!(
        async {
            match tasks.iter().any(Task::is_study) {
                true => practised(&cx.db, &me, oldest(Task::is_study), Some(&cx.zone)).await,
                false => Ok(HashMap::new()),
            }
        },
        links::done_days(&cx.db, &tasks, &me, midnight(oldest(|task| task.link_kind.is_some()), &cx.zone)),
    )?;
    done.practised = practised.remove(&cx.user.id).unwrap_or_default();
    done.material = material.into_iter().map(|((task, _), days)| (task, days)).collect();
    Ok(items(&tasks, &done, start, end, today))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn task(due_on: Option<Date>, repeat_mask: i16) -> Task {
        Task {
            id: Uuid::new_v4(),
            user_id: None,
            group_id: None,
            group_name: None,
            title: "Read".into(),
            notes: String::new(),
            due_on,
            start_minute: None,
            end_minute: None,
            repeat_mask,
            repeat_until: None,
            priority: 0,
            kind: "task".into(),
            link_kind: None,
            link_ref: None,
            link_title: None,
        }
    }

    #[test]
    fn a_series_starts_and_ends() {
        let monday = date(2026, 11, 2);
        let mut every_monday = task(Some(plus(monday, 1)), 0b1);
        every_monday.repeat_until = Some(plus(monday, 14));
        let on: Vec<Date> = (0..30).map(|n| plus(monday, n)).filter(|day| every_monday.falls_on(*day)).collect();
        assert_eq!(on, [plus(monday, 7), plus(monday, 14)]);
    }

    #[test]
    fn an_undone_one_off_is_overdue_and_a_missed_repeat_is_not() {
        let today = date(2026, 11, 5);
        let tasks = [task(Some(date(2026, 10, 1)), 0), task(Some(date(2026, 10, 1)), 0b111_1111), task(None, 0)];
        let shown = items(&tasks, &Done::default(), today, today, today);
        let seen: Vec<_> = shown.iter().map(|item| (item.on, item.overdue)).collect();
        assert_eq!(seen, [(Some(date(2026, 10, 1)), true), (Some(today), false), (None, false)]);
        assert!(items(&tasks[..1], &Done::default(), plus(today, 1), plus(today, 2), today).is_empty());
    }
}
