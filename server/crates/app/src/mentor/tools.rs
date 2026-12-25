//! What the mentor can do in a chat (ADR 0072): tools the model calls (`prompts/tools.json`), run
//! here on the coach's rules. Each returns a card for the screen and a short result for the model.
//! Nothing is saved by a tool except the calendar (ADR 0083), which the card can undo; a goal, a
//! study time, a pause or a reminder becomes real only on a tap. Activities only point at things
//! that exist: today's tasks as the app sent them, or the Writing and Speaking sections.

use super::coach::{self, DEFAULT_MINUTES};
use super::lookups::{self, Args, day_of, number};
use super::prompt::{self, Facts};
use super::{Learner, hhmm, memory};
use crate::promise::{self, HISTORY_DAYS};
use crate::schedule::edit::{self, Edit, Shown};
use crate::schedule::{self, Block, weekday_mask};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use slovar_core::coach::{Goal, GoalKind, Preference, feasibility};
use slovar_core::days::plus;
use slovar_core::promise::{MAX_PAUSE_DAYS, mask_of};
use slovar_kit::input::Text;
use slovar_kit::{At, Cx, Result, together};
use std::sync::LazyLock;

/// As the model is given them.
pub static TOOLS: LazyLock<Box<RawValue>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("prompts/tools.json")).unwrap_or_else(|error| unreachable!("tools.json: {error}"))
});

const MAX_EVENTS: usize = 12;
/// How far ahead one day may be changed.
const DAYS_AHEAD: i64 = 60;
const DAY_END: i64 = 23 * 60;

/// One of today's tasks, as the app made them.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlanItem {
    pub kind: String,
    pub title: String,
    pub count: Option<i64>,
    pub minutes: i64,
    pub level: Option<String>,
    /// What «Начать сейчас» opens: the deck, or the library article.
    #[serde(rename = "deckId")]
    deck_id: Option<Text<0, 64>>,
    #[serde(rename = "articleId")]
    article_id: Option<Text<0, 80>>,
}

pub struct Outcome {
    /// What the screen shows, if anything.
    pub card: Option<Value>,
    /// What the model is told.
    pub result: Value,
}

fn told(result: Value) -> Outcome {
    Outcome { card: None, result }
}

fn refused(why: &str) -> Outcome {
    told(json!({"error": why}))
}

pub async fn run(cx: &Cx, plan: &[PlanItem], name: &str, args: &Args) -> Result<Outcome> {
    let who = Learner::of(cx);
    match name {
        "what_now" => what_now(who, plan).await,
        "suggest_activity" => Ok(suggest_activity(plan, args)),
        "get_week_plan" => week_plan(who).await,
        "propose_goal" => propose_goal(who, args).await,
        "set_schedule" => set_schedule(cx, args).await,
        "change_day" => change_day(cx, args).await,
        "propose_study_times" => propose_study_times(who, args).await,
        "propose_exception" => propose_exception(cx, args).await,
        "propose_reminders" => Ok(propose_reminders(who, args)),
        "offer_replies" => Ok(offer_replies(args)),
        "remember" => Ok(remember(args)),
        "recall" => match text(args, "query", 80) {
            query if query.is_empty() => Ok(refused("no query")),
            query => memory::search(who, &query).await.map(told),
        },
        "show" => show(who, args).await,
        "get_stats" => Ok(told(json!({"stats": prompt::stats(who, &Facts::load(who).await?)}))),
        "get_practice" => lookups::practised(who, args).await.map(told),
        "get_words" => lookups::words(who, args).await.map(told),
        "get_writing" => lookups::writing(who, args).await.map(told),
        "get_speaking" => lookups::speaking(who, args).await.map(told),
        "get_reading" => lookups::reading(who, args).await.map(told),
        "get_assignments" => lookups::assignments(cx).await.map(told),
        "get_calendar" => lookups::calendar(who, args).await.map(told),
        "get_progress" => lookups::progress(who, args).await.map(told),
        _ => Ok(refused(&format!("unknown tool {name}"))),
    }
}

/// One line of text, at most this long; empty if it isn't there.
fn text(args: &Args, name: &str, most: usize) -> String {
    let said = match args.get(name) {
        Some(Value::String(text)) => text.split_whitespace().collect::<Vec<_>>().join(" "),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    };
    said.chars().take(most).collect()
}

fn some(text: String) -> Option<String> {
    Some(text).filter(|text| !text.is_empty())
}

fn items<'a>(args: &'a Args, name: &str) -> &'a [Value] {
    args.get(name).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// `HH:MM`; 24:00 is the end of the day.
fn minute(value: Option<&Value>) -> Option<i16> {
    let (hours, minutes) = value?.as_str()?.trim().split_once([':', '.'])?;
    let right = (1..=2).contains(&hours.len()) && minutes.len() == 2;
    let (hours, minutes): (i16, i16) = (hours.parse().ok()?, minutes.parse().ok()?);
    match (hours, minutes) {
        (24, 0) => Some(1440),
        (0..24, 0..60) if right => Some(hours * 60 + minutes),
        _ => None,
    }
}

fn weekdays(args: &Args) -> i16 {
    let days: Vec<i64> =
        items(args, "weekdays").iter().filter_map(Value::as_i64).filter(|day| (0..=6).contains(day)).collect();
    mask_of(&days)
}

// --- what to do ---

/// A card the screen turns into «Начать сейчас».
fn activity(task: &PlanItem, why: Option<String>) -> Value {
    json!({
        "type": "activity", "kind": task.kind, "deck_id": task.deck_id, "article_id": task.article_id,
        "title": task.title, "minutes": task.minutes, "count": task.count, "why": why,
    })
}

async fn what_now(who: Learner<'_>, plan: &[PlanItem]) -> Result<Outcome> {
    let today = who.today();
    let (blocks, promise) = together!(coach::blocks_on(who, today), promise::of(who.db, who.user))?;
    let (now, time) = (who.minute(), promise.time_on(today));
    let time = time.map(|(start, minutes)| (i64::from(start), i64::from(minutes)));
    let study_time = time.map(|(start, _)| hhmm(start));
    let busy = blocks.iter().find(|b| i64::from(b.start_minute) <= now && now < i64::from(b.end_minute));
    let next = blocks.iter().map(|block| i64::from(block.start_minute)).filter(|start| *start > now).min();
    let (state, until, task, card) = match (busy, plan.first()) {
        (Some(block), _) => {
            let card = json!({"type": "busy", "busy_with": block.title, "until": block.end_minute});
            ("busy", Some(i64::from(block.end_minute)), None, card)
        }
        (None, None) => ("done", None, None, json!({"type": "done"})),
        (None, Some(task)) => ("do", Some(next.unwrap_or(DAY_END)), Some(task), activity(task, None)),
    };
    let result = json!({
        "state": state,
        "local_time": hhmm(now),
        "until": until.map(hhmm),
        "busy_with": busy.map(|block| &block.title),
        "study_time": study_time,
        "in_study_time": busy.is_none()
            && time.is_some_and(|(start, minutes)| (start - 15..start + minutes).contains(&now)),
        "task": task,
        "tasks_left": plan.len(),
    });
    Ok(Outcome { card: Some(card), result })
}

fn suggest_activity(plan: &[PlanItem], args: &Args) -> Outcome {
    let (kind, why) = (text(args, "kind", 20), some(text(args, "why", 160)));
    // A section with no task of its own today is offered with the minutes it usually takes.
    if let Some(minutes) = [("writing", 15), ("speaking", 5)].iter().find(|(name, _)| *name == kind).map(|(_, m)| m) {
        let card = json!({
            "type": "activity", "kind": kind, "deck_id": null, "article_id": null, "title": null,
            "minutes": minutes, "count": null, "why": why,
        });
        return Outcome { card: Some(card), result: json!({"offered": kind}) };
    }
    match plan.iter().find(|task| task.kind == kind) {
        Some(task) => Outcome { card: Some(activity(task, why)), result: json!({"offered": task}) },
        // Say so, rather than invent one.
        None => told(json!({"offered": null, "reason": format!("no {kind} task today")})),
    }
}

// --- the goal and the week ---

async fn week_plan(who: Learner<'_>) -> Result<Outcome> {
    let state = coach::state(who).await?;
    let (goal, seen) = (state.goal.as_ref(), state.feasibility.as_ref());
    let deadline = |goal: &coach::GoalOut| goal.deadline.map(|day| day.to_string()).unwrap_or_default();
    let targets = state.targets.iter().map(|t| json!({"skill": t.skill, "planned": t.planned, "done": t.done}));
    let result = json!({
        "goal": goal.map(|goal| json!({"kind": goal.kind, "target": goal.target, "deadline": deadline(goal)})),
        "status": seen.map(|seen| seen.status),
        "minutes_a_day_needed": seen.and_then(|seen| seen.minutes_a_day_needed),
        "targets": targets.collect::<Vec<_>>(),
        "behind": state.behind,
        "study_time": state.commitment.start_minute.map(|start| hhmm(start.into())),
        "minutes": state.commitment.minutes,
        "promised_days": state.promised.iter().filter(|promised| **promised).count(),
        "studied_days": state.studied.iter().filter(|studied| **studied).count(),
    });
    let mut card = result.clone();
    card["type"] = "week".into();
    Ok(Outcome { card: Some(card), result })
}

/// A goal with an honest check of whether the learner's time reaches it; the tap saves it.
async fn propose_goal(who: Learner<'_>, args: &Args) -> Result<Outcome> {
    let Some(kind) = GoalKind::of(&text(args, "kind", 20)) else { return Ok(refused("unknown goal kind")) };
    let deadline: Option<Date> = text(args, "deadline", 10).parse().ok();
    let (target, why) = (some(text(args, "target", 8)), some(text(args, "why", 300)));
    let start_level = coach::course_level(who).await?;
    let (state, kept) = together!(coach::state(who), coach::kept(who))?;
    let own = [state.commitment.minutes.map(i64::from), kept.mentor_daily_minutes.map(i64::from)];
    let minutes = own.into_iter().flatten().find(|minutes| *minutes > 0).unwrap_or(DEFAULT_MINUTES);
    let goal = Goal { kind, target: target.as_deref(), deadline, start_level };
    let seen = feasibility(&goal, minutes, state.commitment.days(), who.today());
    let card = json!({
        "type": "goal", "kind": kind, "target": target, "deadline": deadline, "why": why, "start_level": start_level,
        "status": seen.status, "hours_needed": seen.hours_needed, "weekly_minutes": seen.weekly_minutes,
        "minutes_a_day_needed": seen.minutes_a_day_needed, "reached_by": seen.reached_by,
    });
    Ok(unsaved(card))
}

/// The model is told what the card shows, and that nothing is saved yet.
fn unsaved(card: Value) -> Outcome {
    let mut result = card.clone();
    result["saved"] = false.into();
    Outcome { card: Some(card), result }
}

async fn propose_study_times(who: Learner<'_>, args: &Args) -> Result<Outcome> {
    let minutes = number(args, "minutes").filter(|minutes| *minutes != 0).unwrap_or(DEFAULT_MINUTES).clamp(5, 120);
    let days = match weekdays(args) {
        0 => promise::of(who.db, who.user).await?.mask_on(who.today()),
        days => days,
    };
    let preference: Option<Preference> =
        args.get("preference").and_then(|preference| Preference::deserialize(preference).ok());
    let options = coach::study_times(who, days, minutes, preference).await?;
    let told = options.iter().map(|option| {
        let mut told = json!(option);
        told["start"] = hhmm(option.start_minute).into();
        told
    });
    let result = json!({"options": told.collect::<Vec<_>>(), "saved": false});
    let card = (!options.is_empty()).then(|| json!({"type": "study_times", "options": options}));
    Ok(Outcome { card, result })
}

// --- the calendar, changed at once (ADR 0083) ---

/// A block as the model reads it: `HH:MM`, not minutes.
fn block_told(block: &Shown) -> Value {
    let (start, end) = (hhmm(block.start_minute.into()), hhmm(block.end_minute.into()));
    json!({"title": block.title, "weekdays": block.weekdays, "date": block.on_date, "start": start, "end": end})
}

fn saved(edit: Edit, dropped: usize) -> Outcome {
    if edit.added.is_empty() && edit.removed.is_empty() {
        return told(json!({"saved": false, "changed": 0, "dropped": dropped}));
    }
    let blocks = |blocks: &[Shown]| blocks.iter().map(block_told).collect::<Vec<_>>();
    Outcome {
        result: json!({
            "saved": true, "added": blocks(&edit.added), "removed": blocks(&edit.removed), "dropped": dropped,
        }),
        card: Some(json!({
            "type": "schedule_saved", "added": edit.added, "removed": edit.removed, "undo": edit.undo,
        })),
    }
}

async fn set_schedule(cx: &Cx, args: &Args) -> Result<Outcome> {
    let new = |raw: &Value| {
        let raw = raw.as_object()?;
        let (title, weekdays) = (some(text(raw, "title", 80))?, weekdays(raw));
        let (start, end) = (minute(raw.get("start"))?, minute(raw.get("end"))?);
        let kind = schedule::Kind::of(&text(raw, "kind", 20));
        let block = Block { title: Text::cut(&title), kind, weekdays, start, end, on_date: None };
        (weekdays != 0 && start != end).then_some(block)
    };
    let gone = |raw: &Value| {
        let raw = raw.as_object()?;
        Some((some(text(raw, "title", 80))?, weekdays(raw)))
    };
    let adding = Some(items(args, "add")).filter(|add| !add.is_empty()).unwrap_or(items(args, "events"));
    let (adding, removing) = (adding.iter().take(MAX_EVENTS), items(args, "remove").iter().take(MAX_EVENTS));
    let asked = adding.len() + removing.len();
    let add: Vec<Block> = adding.filter_map(new).collect();
    let remove: Vec<(String, i16)> = removing.filter_map(gone).collect();
    let dropped = asked - add.len() - remove.len();
    if add.is_empty() && remove.is_empty() {
        return Ok(told(json!({"saved": false, "error": "nothing valid to save", "dropped": dropped})));
    }
    Ok(saved(edit::apply(cx, add, &remove).await?, dropped))
}

/// The date asked for, if it is from today to 60 days ahead.
fn coming(args: &Args, today: Date) -> Option<Date> {
    day_of(args.get("date"), today).filter(|day| (today..=plus(today, DAYS_AHEAD)).contains(day))
}

/// One date changed at once: a usual block off, or something extra.
async fn change_day(cx: &Cx, args: &Args) -> Result<Outcome> {
    let (kind, title) = (text(args, "kind", 20), text(args, "title", 80));
    let day = match coming(args, cx.today()) {
        Some(day) if matches!(kind.as_str(), "skip_day" | "one_off") => day,
        _ => return Ok(refused("need kind and a date from today to 60 days ahead")),
    };
    if kind == "one_off" {
        let times = minute(args.get("start")).zip(minute(args.get("end"))).filter(|(start, end)| start < end);
        let Some((start, end)) = times.filter(|_| !title.is_empty()) else {
            return Ok(refused("a one-off needs a title and HH:MM start < end"));
        };
        let kind = schedule::Kind::of(&text(args, "block_kind", 20));
        let title = Text::cut(&title);
        let block = Block { title, kind, weekdays: weekday_mask(day), start, end, on_date: Some(day) };
        return Ok(saved(edit::apply(cx, vec![block], &[]).await?, 0));
    }
    // The title without its last letter, so a word's ending doesn't matter.
    let title = title.to_lowercase();
    let letters = title.chars().count();
    let stem: String = title.chars().take(if letters > 4 { letters - 1 } else { letters }).collect();
    let blocks = coach::blocks_on(Learner::of(cx), day).await?;
    let usual = blocks.iter().filter(|block| block.repeats && block.title.to_lowercase().contains(&stem));
    let usual: Vec<_> = usual.map(|block| block.id).collect();
    if usual.is_empty() {
        return Ok(told(json!({"error": "no usual block that day", "saved": false})));
    }
    Ok(saved(edit::skip(cx, day, &usual).await?, 0))
}

/// A pause from studying; the tap applies it. A one-day change asked for here is made at once.
async fn propose_exception(cx: &Cx, args: &Args) -> Result<Outcome> {
    let kind = text(args, "kind", 20);
    if matches!(kind.as_str(), "skip_day" | "one_off") {
        return change_day(cx, args).await;
    }
    let today = cx.today();
    let Some(day) = coming(args, today).filter(|_| kind == "pause") else {
        return Ok(refused("need kind pause and a date from today on"));
    };
    let until = day_of(args.get("until"), today).unwrap_or(day).max(day).min(plus(today, MAX_PAUSE_DAYS));
    Ok(unsaved(json!({"type": "exception", "kind": "pause", "date": day, "until": until})))
}

// --- small things ---

/// Only the reminders that would change; nothing to change means no card.
fn propose_reminders(who: Learner<'_>, args: &Args) -> Outcome {
    let user = who.user;
    let current = json!({
        "morning": user.notify_morning, "afternoon": user.notify_afternoon,
        "deadline": user.notify_deadline, "report": user.notify_report,
    });
    let mut changes = json!({});
    for name in ["morning", "afternoon", "deadline", "report"] {
        if let Some(wanted @ Value::Bool(_)) = args.get(name)
            && *wanted != current[name]
        {
            changes[name] = wanted.clone();
        }
    }
    if changes == json!({}) {
        return told(json!({"current": current, "changes": null, "why": "already so"}));
    }
    Outcome {
        card: Some(json!({"type": "reminders", "changes": changes})),
        result: json!({"current": current, "changes": changes, "saved": false}),
    }
}

/// Short answers, each on one line.
fn short(args: &Args, name: &str) -> Vec<String> {
    let line = |value: &Value| match value {
        Value::String(text) => some(text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    items(args, name).iter().filter_map(line).take(4).collect()
}

fn offer_replies(args: &Args) -> Outcome {
    let replies = short(args, "replies");
    let result = json!({"shown": replies.len()});
    Outcome { card: (!replies.is_empty()).then(|| json!({"type": "replies", "replies": replies})), result }
}

fn remember(args: &Args) -> Outcome {
    let kind = args.get("kind").and_then(|kind| memory::Kind::deserialize(kind).ok()).unwrap_or(memory::Kind::Other);
    let Some(text) = some(text(args, "text", 200)) else { return refused("no fact") };
    Outcome {
        result: json!({"offered": text, "saved": false}),
        card: Some(json!({"type": "memory", "kind": kind.code(), "text": text})),
    }
}

// --- components (ADR 0077) ---

/// One interactive component. The model only chooses which, and a question's words; every fact is
/// filled in here.
async fn show(who: Learner<'_>, args: &Args) -> Result<Outcome> {
    let card = match text(args, "component", 20).as_str() {
        "day" => Some(day_card(who, args).await?),
        "words" => words_card(who).await?,
        "day_check" => Some(json!({"type": "day_check", "current": coach::said_on(who, who.today()).await?.day_type})),
        "choice" => {
            let (question, options) = (text(args, "question", 121), short(args, "options"));
            if !(1..=120).contains(&question.chars().count()) || options.len() < 2 {
                return Ok(refused("a choice needs a question of up to 120 characters and 2 to 4 options"));
            }
            Some(json!({"type": "choice", "question": question, "options": options}))
        }
        "celebrate" => celebrate_card(who).await?,
        _ => return Ok(refused("unknown component; use one of day, words, day_check, choice, celebrate")),
    };
    let Some(card) = card else {
        return Ok(told(json!({"shown": false, "why": "nothing to show (no data for it)"})));
    };
    let mut result = card.clone();
    result["shown"] = true.into();
    Ok(Outcome { card: Some(card), result })
}

/// A day on a line: today, or a date up to 60 days ahead.
async fn day_card(who: Learner<'_>, args: &Args) -> Result<Value> {
    let today = who.today();
    let day = coming(args, today).unwrap_or(today);
    let blocks = coach::blocks_on(who, day).await?;
    let (study_start, day_type) = if day == today {
        let state = coach::state(who).await?;
        let moved = state.today.override_mode.as_deref() == Some("moved");
        let start = if moved { state.today.override_start } else { state.commitment.start_minute };
        (start, state.today.day_type)
    } else {
        let (promise, said) = together!(promise::of(who.db, who.user), coach::said_on(who, day))?;
        (promise.time_on(day).filter(|_| promise.promised(day)).map(|(start, _)| start), said.day_type)
    };
    Ok(json!({"type": "day", "date": day, "blocks": blocks, "study_start": study_start, "day_type": day_type}))
}

/// A warm-up: words due, to recall before the real review.
async fn words_card(who: Learner<'_>) -> Result<Option<Value>> {
    const SQL: &str = "SELECT w.headword, w.translation, count(*) OVER () FROM user_word_progress p
        JOIN words w ON w.id = p.word_id WHERE p.user_id = $1 AND p.due_at <= $2 ORDER BY p.due_at LIMIT 5";
    let rows = who.db.rows(SQL, &[&who.user.id, &At(who.now)]).await?;
    let Some(first) = rows.first() else { return Ok(None) };
    let due: i64 = first.try_get(2)?;
    let word = |row: &slovar_kit::db::Row| -> Result<Value> {
        Ok(json!({"en": row.try_get::<_, String>(0)?, "l1": row.try_get::<_, String>(1)?}))
    };
    Ok(Some(json!({"type": "words", "words": rows.iter().map(word).collect::<Result<Vec<_>>>()?, "due": due})))
}

/// Only milestones that are true.
async fn celebrate_card(who: Learner<'_>) -> Result<Option<Value>> {
    const KNOWN: &str = "SELECT count(first_recalled_at) FROM user_word_progress WHERE user_id = $1";
    let today = who.today();
    let ids = [who.user.id];
    let (promise, days, known, state) = together!(
        promise::of(who.db, who.user),
        promise::days(who.db, &ids, who.midnight(plus(today, -HISTORY_DAYS)).0, Some(who.zone)),
        who.db.value::<i64>(KNOWN, &[&who.user.id]),
        coach::state(who),
    )?;
    let days = days.into_values().next().unwrap_or_default();
    // Any practice counts here, as on the home's week.
    let this_week = state.studied.iter().filter(|studied| **studied).count() as i64;
    let streak = promise.week_streak(&days, today) as i64;
    let found: Vec<Value> = [("streak_weeks", streak), ("days_this_week", this_week), ("words_known", known)]
        .into_iter()
        .filter(|(_, value)| *value > 0)
        .map(|(kind, value)| json!({"kind": kind, "value": value}))
        .collect();
    Ok((!found.is_empty()).then(|| json!({"type": "celebrate", "milestones": found})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use slovar_core::promise::weekdays_of;

    #[test]
    fn what_the_model_writes_is_read_carefully() {
        let args =
            json!({"weekdays": [0, 2, 9, "x", 2], "start": "8.05", "end": "24:00", "bad": "25:00", "why": " a \n b "});
        let args = args.as_object().unwrap();
        assert_eq!(weekdays_of(weekdays(args)), [0, 2]);
        assert_eq!((minute(args.get("start")), minute(args.get("end"))), (Some(485), Some(1440)));
        assert_eq!(minute(args.get("bad")), None);
        assert_eq!(text(args, "why", 3), "a b");
        assert!(TOOLS.get().contains("propose_goal"));
    }
}
