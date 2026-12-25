//! The coach's rules (ADR 0071): whether a goal fits the time promised, the goal as a week of
//! practice, the best times to study, and the one small change the weekly look back proposes.
//! Weekdays are a bitmask, Monday = 1; times are minutes from midnight.

use crate::days::{between, plus};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

// --- the goal ---

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GoalKind {
    Ielts,
    Conversation,
    Travel,
    Business,
    Academic,
    General,
}

impl GoalKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Ielts => "ielts",
            Self::Conversation => "conversation",
            Self::Travel => "travel",
            Self::Business => "business",
            Self::Academic => "academic",
            Self::General => "general",
        }
    }

    pub fn of(code: &str) -> Option<Self> {
        let all = [Self::Ielts, Self::Conversation, Self::Travel, Self::Business, Self::Academic, Self::General];
        all.into_iter().find(|kind| kind.code() == code)
    }
}

/// Guided learning hours from zero to each level (Cambridge English): an estimate, shown as one.
const LEVELS: [(&str, i64); 6] = [("A1", 90), ("A2", 190), ("B1", 375), ("B2", 550), ("C1", 750), ("C2", 1100)];
/// IELTS bands as CEFR levels (IELTS's own comparison), highest first.
const BANDS: [(f64, &str); 5] = [(8.5, "C2"), (7.0, "C1"), (5.5, "B2"), (4.0, "B1"), (0.0, "A2")];
/// Within this share of the time needed it is tight, but possible.
const TIGHT: f64 = 0.7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    OnTrack,
    Tight,
    NotPossible,
    Open,
    Reached,
}

/// Whether the promised time reaches the target by the deadline, and what would.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Feasibility {
    pub status: Status,
    pub hours_needed: Option<i64>,
    pub weeks_left: Option<f64>,
    pub weekly_minutes_needed: Option<i64>,
    pub weekly_minutes: i64,
    pub minutes_a_day_needed: Option<i64>,
    /// At the promised pace.
    pub reached_by: Option<Date>,
}

fn hours(level: &str) -> Option<i64> {
    LEVELS.iter().find(|(name, _)| name.eq_ignore_ascii_case(level)).map(|(_, hours)| *hours)
}

/// The first CEFR level a deck's level names («A1–A2» is A1).
pub fn first_level(text: &str) -> Option<&'static str> {
    let text = text.to_uppercase();
    let found = LEVELS.iter().filter_map(|(name, _)| Some((text.find(name)?, *name)));
    found.min().map(|(_, name)| name)
}

/// The hours a target means, from zero: a CEFR level, or an IELTS band.
fn target_hours(kind: GoalKind, target: Option<&str>) -> Option<i64> {
    let target = target.filter(|target| !target.is_empty())?;
    hours(target).or_else(|| {
        let band = (kind == GoalKind::Ielts).then(|| target.replace(',', ".").trim().parse::<f64>().ok()).flatten()?;
        BANDS.iter().find(|(floor, _)| band >= *floor).and_then(|(_, level)| hours(level))
    })
}

pub struct Goal<'a> {
    pub kind: GoalKind,
    pub target: Option<&'a str>,
    pub deadline: Option<Date>,
    pub start_level: Option<&'a str>,
}

pub fn feasibility(goal: &Goal<'_>, minutes_a_day: i64, days_a_week: i64, today: Date) -> Feasibility {
    let weekly = minutes_a_day.max(0) * days_a_week.max(1);
    let open = |status, hours_needed, reached_by| Feasibility {
        status,
        hours_needed,
        weeks_left: None,
        weekly_minutes_needed: None,
        weekly_minutes: weekly,
        minutes_a_day_needed: None,
        reached_by,
    };
    let (Some(target), Some(start)) = (target_hours(goal.kind, goal.target), goal.start_level.and_then(hours)) else {
        return open(Status::Open, None, None);
    };
    let needed_hours = target - start;
    if needed_hours <= 0 {
        return open(Status::Reached, Some(0), None);
    }
    let reached_by = (weekly > 0).then(|| plus(today, needed_hours * 60 * 7 / weekly));
    let Some(deadline) = goal.deadline.filter(|deadline| *deadline > today) else {
        return open(Status::Open, Some(needed_hours), reached_by);
    };
    let weeks = between(today, deadline) as f64 / 7.0;
    let needed = ((needed_hours * 60) as f64 / weeks).round_ties_even() as i64;
    let share = if needed > 0 { weekly as f64 / needed as f64 } else { 1.0 };
    Feasibility {
        status: match share {
            share if share >= 1.0 => Status::OnTrack,
            share if share >= TIGHT => Status::Tight,
            _ => Status::NotPossible,
        },
        hours_needed: Some(needed_hours),
        weeks_left: Some((weeks * 10.0).round_ties_even() / 10.0),
        weekly_minutes_needed: Some(needed),
        weekly_minutes: weekly,
        minutes_a_day_needed: Some((needed as u64).div_ceil(days_a_week.max(1) as u64) as i64),
        reached_by,
    }
}

// --- the goal as a week ---

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Skill {
    Words,
    Reading,
    Writing,
    Speaking,
}

/// Minutes one unit takes, about: a new word with its later reviews and spelling, a text with its
/// questions, an essay, a spoken answer with its feedback.
const UNITS: [(Skill, f64); 4] =
    [(Skill::Words, 1.2), (Skill::Reading, 7.0), (Skill::Writing, 15.0), (Skill::Speaking, 5.0)];

/// Each skill's share of the week, in the order of [`UNITS`].
fn mix(kind: GoalKind) -> [f64; 4] {
    match kind {
        GoalKind::Ielts => [0.25, 0.25, 0.25, 0.25],
        GoalKind::Conversation => [0.35, 0.1, 0.1, 0.45],
        GoalKind::Travel => [0.45, 0.15, 0.0, 0.4],
        GoalKind::Business => [0.3, 0.15, 0.3, 0.25],
        GoalKind::Academic => [0.3, 0.3, 0.3, 0.1],
        GoalKind::General => [0.45, 0.25, 0.1, 0.2],
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    pub skill: Skill,
    pub minutes: i64,
    /// Units a week: words, texts, essays, spoken answers.
    pub planned: i64,
    pub done: i64,
}

impl Target {
    fn share_done(&self) -> f64 {
        (self.done as f64 / self.planned as f64).min(1.0)
    }
}

/// A skill with any share gets at least one unit once the week has room for half of one.
/// `done`: in the order of the skills.
pub fn weekly_targets(kind: GoalKind, weekly_minutes: i64, done: [i64; 4]) -> Vec<Target> {
    let skills = UNITS.into_iter().zip(mix(kind)).zip(done);
    let target = |(((skill, unit), share), done): (((Skill, f64), f64), i64)| {
        let minutes = (weekly_minutes as f64 * share).round_ties_even();
        let planned = (minutes / unit).round_ties_even() as i64;
        let planned = if planned == 0 && share > 0.0 && minutes >= unit / 2.0 { 1 } else { planned };
        (planned > 0).then_some(Target { skill, minutes: minutes as i64, planned, done })
    };
    skills.filter_map(target).collect()
}

/// Skills furthest behind where the week should be by now (`week_share`: 0 on Monday morning, 1 on
/// Sunday night), most behind first; those on pace are left out.
pub fn most_behind(targets: &[Target], week_share: f64) -> Vec<Skill> {
    let unfinished = targets.iter().filter(|target| target.share_done() < 1.0);
    let mut gaps: Vec<(f64, Skill)> = unfinished.map(|t| (week_share - t.share_done(), t.skill)).collect();
    gaps.sort_by(|a, b| b.0.total_cmp(&a.0));
    gaps.into_iter().filter(|(gap, _)| *gap > -0.15).map(|(_, skill)| skill).collect()
}

// --- when to study ---

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub weekdays: i16,
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preference {
    Morning,
    Day,
    Evening,
}

impl Preference {
    fn hours(self) -> std::ops::Range<i64> {
        match self {
            Self::Morning => 6 * 60..12 * 60,
            Self::Day => 12 * 60..17 * 60,
            Self::Evening => 17 * 60..22 * 60,
        }
    }
}

const EARLIEST: i64 = 6 * 60;
const LATEST_END: i64 = 22 * 60 + 30;
/// Kept free around a block, to get there and get going.
const AIR: i64 = 10;
/// Options are at least this far apart, so they are real choices.
const APART: i64 = 120;
/// Tries before the success rate is said out loud.
const TRIES_TO_SAY: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct StudyTime {
    pub start: i64,
    pub score: f64,
    pub reasons: Vec<&'static str>,
    /// How often a study time near here was kept when promised (ADR 0076).
    pub kept: usize,
    pub tried: usize,
}

/// Up to three study times, best first, each free on every chosen day (`weekdays`; none: any).
/// `habit`: when recent sessions started. `record`: each recent day's promised start and whether
/// it was kept, so times that work rise and times that don't sink.
pub fn study_times(
    blocks: &[Block],
    weekdays: i16,
    minutes: i64,
    habit: &[i64],
    preference: Option<Preference>,
    record: &[(i64, bool)],
) -> Vec<StudyTime> {
    let weekdays = if weekdays == 0 { 0b111_1111 } else { weekdays };
    let days: Vec<i16> = (0..7).filter(|day| weekdays >> day & 1 == 1).collect();
    let on = |block: &Block, day: i16| block.weekdays >> day & 1 == 1;
    let mut options: Vec<StudyTime> = Vec::new();
    for start in (EARLIEST..=LATEST_END - minutes).step_by(15) {
        let end = start + minutes;
        let taken = |b: &Block| b.weekdays & weekdays != 0 && b.start < end + AIR && start - AIR < b.end;
        if blocks.iter().any(taken) {
            continue;
        }
        let (mut reasons, mut score) = (vec!["free"], 0.0);
        let near = habit.iter().filter(|minute| (*minute - start).abs() <= 45).count();
        if near > 0 {
            reasons.push("habit");
            score += 3.0 * near.min(5) as f64 / 5.0 + 1.0;
        }
        if preference.is_some_and(|preference| preference.hours().contains(&start)) {
            reasons.push("preferred");
            score += 2.0;
        }
        // Right after a block on most chosen days: a natural cue.
        let cued = |day: &&i16| blocks.iter().any(|b| on(b, **day) && (0..=45).contains(&(start - b.end)));
        if days.iter().filter(cued).count() * 2 >= days.len() {
            reasons.push("after_block");
            score += 1.0;
        }
        // The smoothed success rate, trusted more the more it was tried.
        let tries: Vec<bool> =
            record.iter().filter(|(promised, _)| (promised - start).abs() <= 30).map(|(_, kept)| *kept).collect();
        let (tried, kept) = (tries.len(), tries.iter().filter(|kept| **kept).count());
        if tried > 0 {
            let rate = (kept + 1) as f64 / (tried + 2) as f64;
            score += 6.0 * (rate - 0.5) * tried.min(6) as f64 / 6.0;
            if tried >= TRIES_TO_SAY && kept * 2 > tried {
                reasons.push("works");
            }
        }
        // Late evenings and very early mornings are harder to keep.
        if !(6 * 60 + 30..21 * 60 + 30).contains(&start) {
            score -= 1.0;
        }
        // A gentle lean to the usual study hours, so ties go to early evening.
        score -= (start - 18 * 60).abs() as f64 / 1440.0;
        let score = (score * 1000.0).round_ties_even() / 1000.0;
        options.push(StudyTime { start, score, reasons, kept, tried });
    }
    options.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut chosen: Vec<StudyTime> = Vec::new();
    for option in options {
        if chosen.len() < 3 && chosen.iter().all(|other| (option.start - other.start).abs() >= APART) {
            chosen.push(option);
        }
    }
    chosen
}

// --- the weekly look back ---

/// How last week went against the promise.
#[derive(Clone, Debug)]
pub struct Week {
    pub promised: usize,
    pub kept: usize,
    /// When each studied day began, and how long was studied.
    pub starts: Vec<i64>,
    pub minutes_studied: Vec<i64>,
    pub start: i64,
    pub minutes: i64,
    pub days: i64,
    pub goal: Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proposal {
    EasierMinutes(i64),
    FewerDays(i64),
    MoveTime(i64),
    MoreMinutes(i64),
    Behind,
}

pub fn median(values: &[i64]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    let high = *sorted.get(middle)? as f64;
    Some(if sorted.len().is_multiple_of(2) { (sorted[middle - 1] as f64 + high) / 2.0 } else { high })
}

/// One change at a time, so its effect can be seen. The plan gets easier before it is dropped, and
/// grows only when it is kept with room to spare.
pub fn look_back(week: &Week) -> Option<Proposal> {
    if week.promised >= 2 && week.kept * 2 < week.promised {
        if week.minutes > 10 {
            return Some(Proposal::EasierMinutes((week.minutes - 5).max(10)));
        }
        if week.days > 2 {
            return Some(Proposal::FewerDays(week.days - 1));
        }
    }
    if let Some(usual) = median(&week.starts).filter(|_| week.starts.len() >= 3)
        && (usual - week.start as f64).abs() >= 60.0
    {
        return Some(Proposal::MoveTime((usual / 15.0).round_ties_even() as i64 * 15));
    }
    let plenty = |minutes: f64| minutes >= week.minutes as f64 * 1.2;
    if week.promised >= 2
        && week.kept == week.promised
        && median(&week.minutes_studied).is_some_and(plenty)
        && week.minutes < 60
    {
        return Some(Proposal::MoreMinutes(week.minutes + 5));
    }
    matches!(week.goal, Status::Tight | Status::NotPossible).then_some(Proposal::Behind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const TODAY: Date = date(2026, 11, 19);

    fn goal(target: &'static str, deadline: Option<Date>, start: Option<&'static str>) -> Goal<'static> {
        Goal { kind: GoalKind::Ielts, target: Some(target), deadline, start_level: start }
    }

    #[test]
    fn a_goal_is_checked_honestly() {
        // B1 to B2 is 175 hours: in 25 weeks, 7 hours a week.
        let deadline = Some(plus(TODAY, 175));
        let check = |minutes| feasibility(&goal("6.5", deadline, Some("B1")), minutes, 7, TODAY);
        assert_eq!((check(60).status, check(45).status, check(20).status), {
            (Status::OnTrack, Status::Tight, Status::NotPossible)
        });
        assert_eq!((check(20).weekly_minutes_needed, check(20).minutes_a_day_needed), (Some(420), Some(60)));
        assert_eq!(feasibility(&goal("B1", None, Some("B2")), 20, 5, TODAY).status, Status::Reached);
        assert_eq!(feasibility(&goal("6.5", deadline, None), 20, 5, TODAY).status, Status::Open);
        assert_eq!(first_level("A1–A2"), Some("A1"));
    }

    #[test]
    fn a_week_is_split_by_the_goal_and_tells_what_is_behind() {
        let targets = weekly_targets(GoalKind::Ielts, 140, [29, 0, 0, 7]);
        let planned: Vec<_> = targets.iter().map(|target| (target.skill, target.planned)).collect();
        assert_eq!(planned, [(Skill::Words, 29), (Skill::Reading, 5), (Skill::Writing, 2), (Skill::Speaking, 7)]);
        assert_eq!(most_behind(&targets, 0.5), [Skill::Reading, Skill::Writing]);
        assert!(weekly_targets(GoalKind::Travel, 100, [0; 4]).iter().all(|target| target.skill != Skill::Writing));
    }

    #[test]
    fn a_study_time_is_free_and_leans_to_what_works() {
        let school = [Block { weekdays: 0b1_1111, start: 8 * 60, end: 14 * 60 }];
        let options = study_times(&school, 0b1_1111, 20, &[19 * 60; 5], None, &[]);
        assert_eq!(options.len(), 3);
        assert!((options[0].start - 19 * 60).abs() <= 45);
        assert!(options.iter().all(|o| o.start + 20 + AIR <= 8 * 60 || o.start >= 14 * 60 + AIR));
        let kept = study_times(&school, 0b1_1111, 20, &[], None, &[(9 * 60 + 600, true); 4]);
        assert!(kept[0].reasons.contains(&"works"));
        assert_eq!((kept[0].kept, kept[0].tried), (4, 4));
    }

    #[test]
    fn the_look_back_changes_one_thing() {
        let week = Week {
            promised: 5,
            kept: 1,
            starts: vec![1140],
            minutes_studied: vec![20],
            start: 1140,
            minutes: 20,
            days: 5,
            goal: Status::Open,
        };
        assert_eq!(look_back(&week), Some(Proposal::EasierMinutes(15)));
        assert_eq!(look_back(&Week { minutes: 10, ..week.clone() }), Some(Proposal::FewerDays(4)));
        let kept = Week { kept: 5, starts: vec![1140; 5], minutes_studied: vec![25; 5], ..week };
        assert_eq!(look_back(&kept), Some(Proposal::MoreMinutes(25)));
        assert_eq!(look_back(&Week { starts: vec![1220; 5], ..kept.clone() }), Some(Proposal::MoveTime(1215)));
        let behind = Week { minutes_studied: vec![20; 5], goal: Status::Tight, ..kept };
        assert_eq!(look_back(&behind), Some(Proposal::Behind));
    }
}
