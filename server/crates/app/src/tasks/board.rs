//! A group's tasks on its board (ADR 0085): the days of the group's week each is on, and every
//! member's mark on each of them.

use super::{Mark, Task, TaskOut, links, practised, since_anywhere, task_columns};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::Serialize;
use slovar_core::days::local_date;
use slovar_kit::{Db, Result, together};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

pub struct Member {
    pub user_id: Uuid,
    /// How the board names them.
    pub member_id: Uuid,
    pub zone: TimeZone,
}

#[derive(Serialize)]
pub struct GroupTask {
    task: TaskOut,
    on_today: bool,
    week: [bool; 7],
    marks: BTreeMap<Uuid, [Option<String>; 7]>,
}

pub async fn read(db: &Db, group_id: Uuid) -> Result<Vec<Task>> {
    const SQL: &str = concat!(
        "SELECT ",
        task_columns!(),
        " FROM tasks t JOIN groups g ON g.id = t.group_id WHERE t.group_id = $1 AND t.deleted_at IS NULL"
    );
    db.all(SQL, &[&group_id]).await
}

/// The tasks that fall in the group's week, and those with no date.
pub async fn week(
    db: &Db,
    mut tasks: Vec<Task>,
    members: &[Member],
    week: [Date; 7],
    today: Date,
) -> Result<Vec<GroupTask>> {
    tasks.retain(|task| task.due_on.is_none() || week.iter().any(|day| task.falls_on(*day)));
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = tasks.iter().map(|task| task.id).collect();
    let users: Vec<Uuid> = members.iter().map(|member| member.user_id).collect();
    const MARKS: &str = "SELECT task_id, user_id, \"on\", state, at FROM task_marks
        WHERE task_id = ANY($1) AND user_id = ANY($2)";
    // Each member's days are on their own clock, never the group's (ADR 0095).
    let (marks, material, studied) = together!(
        db.all::<Mark>(MARKS, &[&ids, &users]),
        links::done_days(db, &tasks, &users, since_anywhere(week[0], None)),
        async {
            match tasks.iter().any(Task::is_study) {
                true => practised(db, &users, week[0], None).await,
                false => Ok(HashMap::new()),
            }
        },
    )?;
    let by_id: HashMap<Uuid, &Task> = tasks.iter().map(|task| (task.id, task)).collect();
    let zones: HashMap<Uuid, &TimeZone> = members.iter().map(|member| (member.user_id, &member.zone)).collect();
    let mut states: HashMap<(Uuid, Uuid, Date), String> = HashMap::new();
    // A one-off is done once: on the day it was done, by the member's clock.
    let mut done_on: HashMap<(Uuid, Uuid), Option<Date>> = HashMap::new();
    for mark in marks {
        let (Some(task), Some(zone)) = (by_id.get(&mark.task_id), zones.get(&mark.user_id)) else { continue };
        if mark.early(task, zone) {
            continue;
        }
        if mark.state == "done" {
            done_on.insert((mark.task_id, mark.user_id), Some(local_date(mark.at.0, zone)));
        }
        states.insert((mark.task_id, mark.user_id, mark.on), mark.state);
    }
    let mut also = |task: &Task, user: Uuid, days: &HashSet<Date>| {
        for day in days.iter().filter(|day| task.falls_on(**day)) {
            states.entry((task.id, user, *day)).or_insert_with(|| "done".into());
        }
    };
    for ((task_id, user), days) in &material {
        let Some(task) = by_id.get(task_id) else { continue };
        if task.repeats() {
            also(task, *user, days);
        } else {
            done_on.entry((*task_id, *user)).or_insert_with(|| days.iter().min().copied());
        }
    }
    // A study task with no mark is done on a day the member practised (ADR 0086).
    for task in tasks.iter().filter(|task| task.is_study()) {
        for (user, days) in &studied {
            also(task, *user, days);
            if days.iter().any(|day| task.falls_on(*day)) {
                done_on.entry((task.id, *user)).or_insert(None);
            }
        }
    }
    tasks.sort_by(|a, b| {
        let key = |task: &Task| (task.start_minute.is_none(), task.start_minute, task.title.clone());
        key(a).cmp(&key(b))
    });
    let shown = tasks.iter().map(|task| {
        let marks = members.iter().map(|member| {
            let state = |day: Date| states.get(&(task.id, member.user_id, day)).cloned();
            let marks = if task.repeats() {
                week.map(|day| if task.falls_on(day) { state(day) } else { None })
            } else {
                // Shown on the day it was done when that is this week, else on its day.
                let done = done_on.get(&(task.id, member.user_id));
                let place = done.copied().flatten().filter(|day| week.contains(day));
                let place = place.or(task.due_on).unwrap_or(today);
                week.map(|day| done.filter(|_| day == place).map(|_| "done".to_owned()))
            };
            (member.member_id, marks)
        });
        GroupTask {
            task: task.into(),
            on_today: task.falls_on(today) || !task.repeats() && task.due_on.is_none(),
            week: week.map(|day| if task.due_on.is_some() { task.falls_on(day) } else { day == today }),
            marks: marks.collect(),
        }
    });
    Ok(shown.collect())
}
