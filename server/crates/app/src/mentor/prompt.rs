//! What the model is told about the learner: the prompt of every answer, and the statistics it asks
//! for (`get_stats`, ADR 0079). The words are in `prompts/`; every fact comes from here, in one
//! trip to the database.

use super::coach::{self, DayBlock};
use super::practice::{self, Practice};
use super::tools::PlanItem;
use super::{Learner, hhmm};
use crate::bank;
use crate::locale::texts;
use crate::promise::{self, HISTORY_DAYS};
use jiff::Timestamp;
use jiff::civil::Date;
use slovar_core::days::{between, local_date, plus, week_of};
use slovar_core::promise::{Days, Promise, done, weekdays_of};
use slovar_kit::db::Row;
use slovar_kit::{At, Result, record, together};
use std::collections::HashMap;
use std::fmt::Write;

const SYSTEM: &str = include_str!("prompts/system.txt");
const STATS: &str = include_str!("prompts/stats.txt");

record! {
    #[derive(Default)]
    struct Words {
        in_progress: i64, learned: i64, mastered: i64, nearly: i64, due: i64, overdue: i64, upcoming: i64,
        today: i64, this_week: i64, last_week: i64, spelling: i64, decks: i64
    }
}
record! {
    #[derive(Default)]
    struct Lessons {
        first_at: Option<At>, last_at: Option<At>, this_week: i64, active_weeks: i64
    }
}
record! {
    #[derive(Default)]
    struct Answers { rated: i64, kept: i64, reviews: i64, spelled: i64, right: i64, read: i64, understood: i64 }
}
record! {
    struct Due { title: String, due: i64, started: i64 }
}

/// All the mentor is told about a learner.
pub struct Facts {
    promise: Promise,
    days: Days,
    words: Words,
    lessons: Lessons,
    answers: Answers,
    lessons_today: Vec<(String, i64)>,
    log: Vec<Practice>,
    due_decks: Vec<Due>,
    spelling_deck: Option<(String, i64)>,
    hard_deck: Option<(String, i64)>,
    last_deck: Option<String>,
    level: Option<String>,
    /// Library articles answered, newest first.
    read: Vec<(String, Timestamp)>,
    due_words: Vec<String>,
    hard_words: Vec<String>,
    blocks: Vec<DayBlock>,
    day_type: Option<String>,
    goal: coach::Kept,
}

fn counted(row: &Row) -> Result<(String, i64)> {
    Ok((row.try_get(0)?, row.try_get(1)?))
}

impl Facts {
    pub async fn load(who: Learner<'_>) -> Result<Self> {
        const WORDS: &str = "SELECT count(*) AS in_progress, count(first_recalled_at) AS learned,
                count(*) FILTER (WHERE first_recalled_at IS NOT NULL AND due_at >= $2::timestamptz + interval '21 days') AS mastered,
                count(*) FILTER (WHERE first_recalled_at IS NOT NULL AND due_at >= $2::timestamptz + interval '14 days'
                    AND due_at < $2::timestamptz + interval '21 days') AS nearly,
                count(*) FILTER (WHERE due_at <= $2) AS due,
                count(*) FILTER (WHERE due_at <= $2::timestamptz - interval '7 days') AS overdue,
                count(*) FILTER (WHERE due_at > $2 AND due_at <= $2::timestamptz + interval '3 days') AS upcoming,
                count(*) FILTER (WHERE first_recalled_at >= $3 AND first_recalled_at < $4) AS today,
                count(*) FILTER (WHERE first_recalled_at >= $2::timestamptz - interval '7 days' AND first_recalled_at < $2) AS this_week,
                count(*) FILTER (WHERE first_recalled_at >= $2::timestamptz - interval '14 days'
                    AND first_recalled_at < $2::timestamptz - interval '7 days') AS last_week,
                (SELECT count(*) FROM spelling_progress WHERE user_id = $1 AND due_at <= $2) AS spelling,
                (SELECT count(DISTINCT w.deck_id) FROM deck_words w
                    JOIN user_word_progress p ON p.word_id = w.word_id AND p.user_id = $1) AS decks
            FROM user_word_progress WHERE user_id = $1";
        const LESSONS: &str = "SELECT min(completed_at) AS first_at, max(completed_at) AS last_at,
                count(*) FILTER (WHERE completed_at >= $3 AND completed_at < $2 AND kind IN ('study', 'hard')) AS this_week,
                least(4, count(DISTINCT date_trunc('week', completed_at AT TIME ZONE $4::text))
                    FILTER (WHERE completed_at >= $2::timestamptz - interval '28 days')) AS active_weeks
            FROM learning_sessions WHERE user_id = $1";
        const ANSWERS: &str = "SELECT count(rating) AS rated, count(*) FILTER (WHERE rating >= 2) AS kept,
                count(rating) FILTER (WHERE answered_at < $2) AS reviews,
                count(correct) FILTER (WHERE exercise_type = 'spelling') AS spelled,
                count(*) FILTER (WHERE exercise_type = 'spelling' AND correct) AS right,
                (SELECT count(correct) FROM reading_answers WHERE user_id = $1) AS read,
                (SELECT count(*) FROM reading_answers WHERE user_id = $1 AND correct) AS understood
            FROM review_attempts WHERE user_id = $1 AND answered_at >= $2::timestamptz - interval '7 days'";
        const TODAY: &str = "SELECT kind, count(*) FROM learning_sessions
            WHERE user_id = $1 AND completed_at >= $2 AND completed_at < $3 GROUP BY kind ORDER BY kind";
        const DUE: &str = "SELECT d.title, count(*) FILTER (WHERE p.due_at <= $2) AS due, count(*) AS started
            FROM user_word_progress p JOIN deck_words w ON w.word_id = p.word_id JOIN decks d ON d.id = w.deck_id
            WHERE p.user_id = $1 GROUP BY d.id HAVING count(*) FILTER (WHERE p.due_at <= $2) > 0
            ORDER BY 2 DESC, d.level_order LIMIT 5";
        const SPELLING_DECK: &str = "SELECT d.title, count(*) FROM spelling_progress p
            JOIN deck_words w ON w.word_id = p.word_id JOIN decks d ON d.id = w.deck_id
            WHERE p.user_id = $1 AND p.due_at <= $2 GROUP BY d.id ORDER BY 2 DESC LIMIT 1";
        const HARD_DECK: &str = "SELECT d.title, count(*) FROM review_attempts r
            JOIN deck_words w ON w.word_id = r.word_id JOIN decks d ON d.id = w.deck_id
            WHERE r.user_id = $1 AND r.answered_at >= $2::timestamptz - interval '7 days' AND r.rating = 1
            GROUP BY d.id ORDER BY 2 DESC LIMIT 1";
        const LAST_DECK: &str = "SELECT d.title FROM learning_sessions s JOIN decks d ON d.id = s.deck_id
            WHERE s.user_id = $1 AND s.completed_at IS NOT NULL AND s.kind IN ('study', 'hard', 'spelling')
            ORDER BY s.completed_at DESC LIMIT 1";
        const READ: &str = "SELECT reading_ref, max(sent_at) FROM reading_answers
            WHERE user_id = $1 AND reading_ref LIKE 'library:%' GROUP BY reading_ref ORDER BY 2 DESC";
        const DUE_WORDS: &str = "SELECT w.headword || ' (' || w.translation || ')' FROM user_word_progress p
            JOIN words w ON w.id = p.word_id WHERE p.user_id = $1 AND p.due_at <= $2 ORDER BY p.due_at LIMIT 5";
        const HARD_WORDS: &str = "SELECT w.headword || ' (' || w.translation || ')' FROM review_attempts r
            JOIN words w ON w.id = r.word_id
            WHERE r.user_id = $1 AND r.answered_at >= $2::timestamptz - interval '7 days' AND r.rating = 1
            GROUP BY w.id HAVING count(*) >= 2 ORDER BY count(*) DESC LIMIT 3";
        let (db, me, today) = (who.db, &who.user.id, who.today());
        let (now, start, end) = (At(who.now), who.midnight(today), who.midnight(plus(today, 1)));
        let (monday, zone) = (who.midnight(week_of(today)[0]), who.zone_name());
        let ids = [who.user.id];
        let ((promise, days, words, lessons, answers, lessons_today, log, due_decks), more) = together!(
            async {
                together!(
                    promise::of(db, who.user),
                    promise::days(db, &ids, who.midnight(plus(today, -HISTORY_DAYS)).0, Some(who.zone)),
                    db.first::<Words>(WORDS, &[me, &now, &start, &end]),
                    db.first::<Lessons>(LESSONS, &[me, &now, &monday, &zone]),
                    db.first::<Answers>(ANSWERS, &[me, &now]),
                    db.rows(TODAY, &[me, &start, &end]),
                    practice::between(who, today, today),
                    db.all::<Due>(DUE, &[me, &now]),
                )
            },
            async {
                together!(
                    async {
                        together!(
                            db.opt(SPELLING_DECK, &[me, &now]),
                            db.opt(HARD_DECK, &[me, &now]),
                            db.column::<String>(LAST_DECK, &[me]),
                            coach::deck_level(who),
                            db.rows(READ, &[me]),
                        )
                    },
                    db.column::<String>(DUE_WORDS, &[me, &now]),
                    db.column::<String>(HARD_WORDS, &[me, &now]),
                    coach::blocks_on(who, today),
                    coach::said_on(who, today),
                    coach::kept(who),
                )
            },
        )?;
        let ((spelling_deck, hard_deck, last_deck, level, read), due_words, hard_words, blocks, said, goal) = more;
        Ok(Self {
            promise,
            days: days.into_values().next().unwrap_or_default(),
            words: words.unwrap_or_default(),
            lessons: lessons.unwrap_or_default(),
            answers: answers.unwrap_or_default(),
            lessons_today: lessons_today.iter().map(counted).collect::<Result<_>>()?,
            log,
            due_decks,
            spelling_deck: spelling_deck.as_ref().map(counted).transpose()?,
            hard_deck: hard_deck.as_ref().map(counted).transpose()?,
            last_deck: last_deck.into_iter().next(),
            level,
            read: read.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?))).collect::<Result<_>>()?,
            due_words,
            hard_words,
            blocks,
            day_type: said.day_type,
            goal,
        })
    }
}

fn part_of_day(hour: i8) -> &'static str {
    match hour {
        5..12 => "morning",
        12..17 => "afternoon",
        17..21 => "evening",
        _ => "night",
    }
}

fn language(code: Option<&str>) -> &'static str {
    match code {
        Some("en") => "English",
        Some("uz") => "Uzbek",
        Some("kk") => "Kazakh",
        Some("ky") => "Kyrgyz",
        Some("tg") => "Tajik",
        _ => "Russian",
    }
}

/// How the reply to each tip on the screen should sound.
fn tone(tip: &str) -> Option<&'static str> {
    Some(match tip {
        "firstRun" => "Tone: welcoming and simple — the learner is brand new.",
        "newLearner" => "Tone: encouraging — first week, build confidence.",
        "returner" => "Tone: warm and forward-looking — acknowledge the absence without judgment.",
        "streakMilestone" => "Tone: celebratory — a genuine milestone worth marking.",
        "bigBacklog" => "Tone: pragmatic and calm — help them prioritize without feeling overwhelmed.",
        "allCaughtUp" => "Tone: upbeat — they finished everything, suggest what's next.",
        "streakKeep" => "Tone: affirming — acknowledge the active streak and reinforce the habit.",
        "dueInDeck" => "Tone: focused — there is a clear deck to tackle; help them commit to it.",
        "spellingAwaits" => "Tone: confident — spelling practice builds real fluency; be matter-of-fact.",
        "readingFresh" => "Tone: inviting — reading is enrichment; suggest it gently.",
        "default" => "Tone: warm and steady — no particular urgency; just consistent encouragement.",
        _ => return None,
    })
}

fn day_type_line(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "study" => "ordinary study day: the usual plan.",
        "light" => "light day: about half the usual plan, the most important first.",
        "weekend" => "day off: the usual plan, at any free time.",
        "sick" => "sick day: nothing is asked and nothing counts as missed.",
        "exam" => "exam day: only the 5-minute minimum.",
        _ => return None,
    })
}

fn plural(n: i64, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

fn percent(part: i64, whole: i64) -> String {
    if whole == 0 {
        return "no data yet".into();
    }
    format!("{}%", (100.0 * part as f64 / whole as f64).round_ties_even())
}

/// How long since the first lesson.
fn tenure(first: Timestamp, now: Timestamp) -> String {
    match now.duration_since(first).as_hours() / 24 {
        ..=0 => "today".into(),
        1 => "yesterday".into(),
        days @ 2..7 => format!("{days} days"),
        days @ 7..28 => format!("{} {}", days / 7, plural(days / 7, "week", "weeks")),
        days => format!("{} {}", days / 30, plural(days / 30, "month", "months")),
    }
}

fn ago(day: Date, today: Date) -> String {
    match between(day, today) {
        0 => "today".into(),
        1 => "yesterday".into(),
        days => format!("{days} days ago"),
    }
}

/// `{NAME}` for `values["NAME"]`, once over: what a learner wrote is never read as a placeholder.
fn fill(template: &str, values: &HashMap<&str, String>) -> String {
    let mut filled = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        filled += before;
        match after.split_once('}').and_then(|(name, after)| Some((values.get(name)?, after))) {
            Some((value, after)) => {
                filled += value;
                rest = after;
            }
            None => {
                filled.push('{');
                rest = after;
            }
        }
    }
    filled + rest
}

pub fn system(who: Learner<'_>, facts: &Facts, plan: Option<&[PlanItem]>, tip: Option<&str>) -> String {
    let text = texts(who.user.ui_language.as_deref());
    let local = who.zone.to_datetime(who.now);
    let (today, words) = (local.date(), &facts.words);
    let part = part_of_day(local.hour());
    let practised = facts.log.iter().any(|practice| practice.finished) || !facts.lessons_today.is_empty();
    let promised_today = facts.promise.mask_on(today) & crate::schedule::weekday_mask(today) != 0;
    let days = weekdays_of(facts.promise.mask_on(today));
    let week = week_of(today);
    let studied = week.iter().filter(|day| done(&facts.days, **day)).count() as i64;
    let streak = facts.promise.week_streak(&facts.days, today);
    let optional = |value: Option<String>| value.unwrap_or_default();

    let pace = who.user.daily_target_words.filter(|target| *target > 0).map(|target| {
        let (target, met) = (i64::from(target), words.today);
        let so_far = match met {
            0 => "none yet today".into(),
            met if met == target => format!("{met} today — target reached ✓"),
            met if met > target => format!("{met} today — exceeded ({} bonus)", met - target),
            met => format!("{met} today, {} remaining", target - met),
        };
        format!("- Daily target: {target} new words/day ({so_far})\n")
    });
    let mut schedule = String::new();
    if !facts.blocks.is_empty() {
        schedule += "Today's schedule (local time):\n";
        for block in &facts.blocks {
            let (start, end) = (hhmm(block.start_minute.into()), hhmm(block.end_minute.into()));
            let _ = writeln!(schedule, "  - {start}–{end} {} ({})", block.title, block.kind);
        }
    }
    if let Some(line) = facts.day_type.as_deref().and_then(day_type_line) {
        let _ = writeln!(schedule, "Today: {line}");
    }
    let lessons: Vec<String> = facts.lessons_today.iter().map(|(kind, n)| format!("{n} {kind}")).collect();
    let lessons_today = if lessons.is_empty() {
        "none".into()
    } else {
        format!("{} ({})", facts.lessons_today.iter().map(|(_, n)| n).sum::<i64>(), lessons.join(", "))
    };
    let goal = facts.goal.mentor_goal.as_ref().filter(|goal| !goal.is_empty());
    let budget = facts.goal.mentor_daily_minutes.filter(|minutes| *minutes > 0);
    let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let promised: Vec<&str> = days.iter().map(|day| names[*day as usize]).collect();
    let values = HashMap::from([
        ("LANGUAGE", language(who.user.ui_language.as_deref()).to_owned()),
        ("NAME", who.user.name.clone().unwrap_or_else(|| text.mentor_learner_name.into())),
        ("LOCAL_DATE", today.to_string()),
        ("LOCAL_TIME", local.strftime("%H:%M").to_string()),
        ("TIME_OF_DAY", part.into()),
        ("DAY_OF_WEEK", local.strftime("%A").to_string()),
        ("TIME_ZONE", who.zone_name().into()),
        ("STREAK", if streak == 0 { text.mentor_streak_none.into() } else { (text.mentor_streak_weeks)(streak) }),
        ("SESSIONS_TODAY", lessons_today),
        ("DUE_VOCAB", words.due.to_string()),
        (
            "OVERDUE_VOCAB_PART",
            if words.overdue > 0 { format!(" ({} overdue >7 days)", words.overdue) } else { String::new() },
        ),
        ("DUE_SPELLING", words.spelling.to_string()),
        ("PROMISED_DAYS", if promised.is_empty() { "none".into() } else { promised.join(", ") }),
        (
            "DAYS_THIS_WEEK",
            if days.is_empty() {
                format!("{studied} {}", plural(studied, "day", "days"))
            } else {
                format!("{studied} of {} promised", days.len())
            },
        ),
        (
            "PROMISE_LINE",
            match (promised_today, practised) {
                (true, true) => "- Today is a promised study day — sessions done ✓\n".into(),
                (true, false) => "- Today is a promised study day — not yet studied\n".into(),
                _ => String::new(),
            },
        ),
        ("PACE_LINE", optional(pace)),
        ("LEVEL_LINE", optional(facts.level.as_ref().map(|level| format!("- Current course level: {level}\n")))),
        ("GOAL_LINE", optional(goal.map(|goal| format!("- Learning goal: {goal}\n")))),
        ("BUDGET_LINE", optional(budget.map(|minutes| format!("- Daily study budget: {minutes} minutes\n")))),
        ("SCHEDULE_SECTION", schedule),
        (
            "LAST_STUDIED_DECK_LINE",
            optional(facts.last_deck.as_ref().map(|deck| format!("- Last studied deck: {deck}\n"))),
        ),
        ("PLAN_SECTION", practice::lines(who, &facts.log) + &plan_section(plan)),
        ("TIP_LINE", optional(tip.filter(|tip| !tip.is_empty()).map(|tip| format!("Tip shown to learner: {tip}\n")))),
        ("TONE_HINT", optional(tip.and_then(tone).map(|tone| format!("{tone}\n")))),
        (
            "URGENCY_HINT",
            if promised_today && !practised && matches!(part, "evening" | "night") {
                format!("Note: it is already {part} and the learner has not studied today — this is a promised day.\n")
            } else {
                String::new()
            },
        ),
    ]);
    fill(SYSTEM, &values)
}

fn plan_section(plan: Option<&[PlanItem]>) -> String {
    let Some(plan) = plan else { return String::new() };
    if plan.is_empty() {
        return "Today's plan: nothing left to do (all done or nothing due).\n".into();
    }
    let mut section = String::from("Today's recommended plan, still to do (tasks already done are no longer in it):\n");
    for PlanItem { kind, title, count, minutes, level, .. } in plan {
        let count = count.unwrap_or(0);
        let level = level.as_ref().filter(|level| !level.is_empty()).map(|level| format!(" ({level})"));
        let level = level.unwrap_or_default();
        let _ = match kind.as_str() {
            "vocab" => writeln!(section, "  - Vocabulary: \"{title}\" — {count} words (~{minutes} min)"),
            "spelling" => writeln!(section, "  - Spelling: \"{title}\" — {count} words (~{minutes} min)"),
            "reading" => writeln!(section, "  - Reading: \"{title}\"{level} — {minutes} min"),
            "writing" => writeln!(section, "  - Writing: {minutes} min"),
            _ => writeln!(section, "  - Speaking: {minutes} min"),
        };
    }
    section
}

/// The statistics that aren't in every prompt.
pub fn stats(who: Learner<'_>, facts: &Facts) -> String {
    let (today, words, lessons, answers) = (who.today(), &facts.words, &facts.lessons, &facts.answers);
    let last = lessons.last_at.map_or("never".into(), |At(last)| {
        let day = local_date(last, who.zone);
        if day != today {
            return ago(day, today);
        }
        match who.now.duration_since(last).as_hours() {
            ..=0 => "less than an hour ago".into(),
            1 => "1 hour ago".into(),
            hours => format!("{hours} hours ago"),
        }
    });
    let month = facts.days.iter().filter(|(day, day_of)| **day > plus(today, -30) && **day <= today && day_of.finished);
    let deck_line = |deck: &Option<(String, i64)>, says: fn(&str, i64) -> String| {
        deck.as_ref().map(|(title, n)| says(title, *n)).unwrap_or_default()
    };
    let listed = |label: &str, words: &[String]| {
        if words.is_empty() { String::new() } else { format!("- {label}: {}\n", words.join(", ")) }
    };
    let mut decks = String::new();
    if !facts.due_decks.is_empty() {
        decks += "Top decks due today (most due first):\n";
        for Due { title, due, started } in &facts.due_decks {
            let started = if started > due { format!(" / {started} in progress") } else { String::new() };
            let _ = writeln!(decks, "  - {title}: {due} due{started}");
        }
    }
    let values = HashMap::from([
        ("STUDYING_SINCE", lessons.first_at.map_or("unknown".into(), |At(first)| tenure(first, who.now))),
        ("LAST_STUDY", last),
        ("WORDS_IN_PROGRESS", words.in_progress.to_string()),
        ("WORDS_LEARNED", words.learned.to_string()),
        ("WORDS_MASTERED", words.mastered.to_string()),
        ("WORDS_NEARLY_MASTERED", words.nearly.to_string()),
        ("WORDS_THIS_WEEK", words.this_week.to_string()),
        ("WORDS_LAST_WEEK", words.last_week.to_string()),
        ("SESSIONS_THIS_WEEK", lessons.this_week.to_string()),
        ("REVIEWS_THIS_WEEK", answers.reviews.to_string()),
        ("VOCAB_UPCOMING_3DAYS", words.upcoming.to_string()),
        ("ACTIVE_WEEKS", lessons.active_weeks.to_string()),
        ("DAYS_STUDIED_MONTH", month.count().to_string()),
        ("RETENTION", percent(answers.kept, answers.rated)),
        ("SPELLING_ACCURACY", percent(answers.right, answers.spelled)),
        ("READING_ACCURACY", percent(answers.understood, answers.read)),
        ("WORDS_TODAY", words.today.to_string()),
        ("SAMPLE_DUE_LINE", listed("Sample words due today (most overdue first)", &facts.due_words)),
        ("STRUGGLING_LINE", listed("Words the learner has been struggling with this week", &facts.hard_words)),
        (
            "TOTAL_DECKS_LINE",
            if words.decks > 0 {
                format!("- Total vocabulary decks: {} {}\n", words.decks, plural(words.decks, "deck", "decks"))
            } else {
                String::new()
            },
        ),
        ("DECK_SECTION", decks),
        (
            "SPELLING_DECK_LINE",
            deck_line(&facts.spelling_deck, |title, n| {
                format!("Top deck for spelling today: {title} ({n} {})\n", plural(n, "word", "words"))
            }),
        ),
        (
            "STRUGGLE_DECK_LINE",
            deck_line(&facts.hard_deck, |title, n| {
                format!("Deck with most 'again' this week: {title} ({n} {})\n", plural(n, "time", "times"))
            }),
        ),
        ("READING_SECTION", reading_section(who, &facts.read)),
        ("READING_LEVEL_LINE", reading_levels(&facts.read)),
    ]);
    fill(STATS, &values)
}

fn reading_section(who: Learner<'_>, read: &[(String, Timestamp)]) -> String {
    let Some((_, last)) = read.first() else { return String::new() };
    let title = |(reference, _): &(String, Timestamp)| {
        bank::LIBRARY.get(reference).map(|article| format!("\"{} ({})\"", article.title, article.level))
    };
    let recent: Vec<String> = read.iter().take(2).filter_map(title).collect();
    let recent = if recent.is_empty() { String::new() } else { format!(" (most recent: {})", recent.join(", ")) };
    let last = ago(local_date(*last, who.zone), who.today());
    format!("Library articles read: {} of {}{recent}, last read {last}\n", read.len(), bank::LIBRARY.len())
}

fn reading_levels(read: &[(String, Timestamp)]) -> String {
    let at = |level: &str| {
        let there = bank::LIBRARY.values().filter(|article| article.level == level).count();
        let done = read.iter().filter(|(reference, _)| bank::LIBRARY.get(reference).is_some_and(|a| a.level == level));
        (there > 0).then(|| format!("{level} {}/{there}", done.count()))
    };
    let levels: Vec<String> = ["A1", "A2", "B1", "B2", "C1"].into_iter().filter_map(at).collect();
    format!("Reading library by level (read/available): {}\n", levels.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_learner_wrote_is_never_a_placeholder() {
        let values = HashMap::from([("NAME", "{GOAL}".to_owned()), ("GOAL", "secret".to_owned())]);
        assert_eq!(fill("Hi {NAME}, {unknown} {", &values), "Hi {GOAL}, {unknown} {");
    }

    /// Every placeholder in the prompts is one that is filled: a new one can't be forgotten.
    #[test]
    fn the_prompts_name_only_what_is_filled() {
        let source = include_str!("prompt.rs");
        for template in [SYSTEM, STATS] {
            for piece in template.split('{').skip(1) {
                let name = piece.split('}').next().unwrap();
                assert!(source.contains(&format!("\"{name}\",")), "{name}");
            }
        }
    }
}
