//! What the mentor can look up (ADR 0079): every part of the app, the learner's own data only.
//! Each returns plain facts for the model; none writes.

use super::coach::{self, Activity};
use super::practice;
use super::{Learner, hhmm};
use crate::bank;
use crate::promise;
use crate::study::shelf::Shelf;
use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Map, Value, json};
use slovar_core::days::{between, local_date, plus};
use slovar_kit::{At, Cx, Result, together};
use std::collections::BTreeMap;

pub type Args = Map<String, Value>;

/// One lookup of practice covers at most a month, and reaches no further back than three.
const MAX_DAYS: i64 = 31;
const BACK_DAYS: i64 = 90;

/// `YYYY-MM-DD`, `today`, `yesterday` or `tomorrow`.
pub fn day_of(said: Option<&Value>, today: Date) -> Option<Date> {
    let said = said?.as_str()?.trim().to_lowercase();
    match said.as_str() {
        "today" => Some(today),
        "yesterday" => Some(plus(today, -1)),
        "tomorrow" => Some(plus(today, 1)),
        date => date.get(..10)?.parse().ok(),
    }
}

/// A number the model may have written as text.
pub fn number(args: &Args, name: &str) -> Option<i64> {
    let value = args.get(name)?;
    value.as_i64().or_else(|| value.as_f64().map(|n| n as i64)).or_else(|| value.as_str()?.trim().parse().ok())
}

fn limit(args: &Args, usual: i64, most: i64) -> i64 {
    number(args, "limit").filter(|limit| *limit != 0).unwrap_or(usual).clamp(1, most)
}

pub async fn practised(who: Learner<'_>, args: &Args) -> Result<Value> {
    let today = who.today();
    let end = day_of(args.get("to"), today).unwrap_or(today);
    let start = day_of(args.get("from"), today).unwrap_or(plus(end, -6));
    let end = end.min(today);
    let start = start.max(plus(today, -BACK_DAYS)).max(plus(end, 1 - MAX_DAYS));
    if start > end {
        return Ok(json!({"error": "the dates are the wrong way round or in the future"}));
    }
    let mut days: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let log = practice::between(who, start, end).await?;
    let mut finished: Vec<Date> = log.iter().filter(|practice| practice.finished).map(|p| p.day).collect();
    finished.sort_unstable();
    finished.dedup();
    for practice in &log {
        days.entry(practice.day.to_string()).or_default().push(practice.told(who));
    }
    Ok(json!({
        "from": start,
        "to": end,
        "days_practised": finished.len(),
        "days": days,
        "note": "complete records: a day not listed had no practice in the app",
    }))
}

/// Words by state, and how many there are in each: struggling (forgotten after being learned),
/// due, learned, or new this week.
pub async fn words(who: Learner<'_>, args: &Args) -> Result<Value> {
    const COUNTS: &str = "SELECT count(*) FILTER (WHERE lapses > 0), count(*) FILTER (WHERE due_at <= $2),
            count(first_recalled_at), count(*) FILTER (WHERE introduced_at >= $2::timestamptz - interval '7 days')
        FROM user_word_progress WHERE user_id = $1";
    macro_rules! listed {
        ($which:literal, $order:literal) => {
            concat!(
                "SELECT w.headword, w.translation, p.lapses, p.incorrect_count, p.due_at FROM user_word_progress p
                JOIN words w ON w.id = p.word_id WHERE p.user_id = $1 AND $2::timestamptz IS NOT NULL AND ",
                $which,
                " ORDER BY ",
                $order,
                " LIMIT $3"
            )
        };
    }
    let (state, sql) = match args.get("state").and_then(Value::as_str) {
        Some("struggling") => ("struggling", listed!("p.lapses > 0", "p.lapses DESC, p.incorrect_count DESC")),
        Some("learned") => ("learned", listed!("p.first_recalled_at IS NOT NULL", "p.first_recalled_at DESC")),
        Some("new") => {
            ("new", listed!("p.introduced_at >= $2::timestamptz - interval '7 days'", "p.introduced_at DESC"))
        }
        _ => ("due", listed!("p.due_at <= $2", "p.due_at")),
    };
    let (me, now, limit) = (&who.user.id, At(who.now), limit(args, 10, 20));
    let (counts, rows) = together!(who.db.one(COUNTS, &[me, &now]), who.db.rows(sql, &[me, &now, &limit]))?;
    let mut found = Vec::new();
    for row in &rows {
        found.push(json!({
            "word": row.try_get::<_, String>(0)?,
            "translation": row.try_get::<_, String>(1)?,
            "forgotten": row.try_get::<_, i32>(2)?,
            "wrong_answers": row.try_get::<_, i32>(3)?,
            "next_review": local_date(row.try_get(4)?, who.zone),
        }));
    }
    let count = |n: usize| counts.try_get::<_, i64>(n);
    Ok(json!({
        "state": state,
        "counts": {"struggling": count(0)?, "due": count(1)?, "learned": count(2)?, "new": count(3)?},
        "words": found,
    }))
}

/// Recent essays with their feedback: an IELTS band and its four criteria (ADR 0081), or for older
/// ones the level and five scores.
pub async fn writing(who: Learner<'_>, args: &Args) -> Result<Value> {
    const SQL: &str = "SELECT created_at, question_id, status, answer, evaluation, count(*) OVER ()
        FROM writing_submissions WHERE user_id = $1 ORDER BY created_at DESC LIMIT $2";
    let rows = who.db.rows(SQL, &[&who.user.id, &limit(args, 3, 5)]).await?;
    let mut essays = Vec::new();
    for row in &rows {
        let question: String = row.try_get(1)?;
        let found: Value = row.try_get::<_, Option<Value>>(4)?.unwrap_or_default();
        let listed = |name: &str| found[name].as_array().map(Vec::as_slice).unwrap_or_default();
        let criteria = |shape: &dyn Fn(&Value) -> Value| {
            let all = found["criteria"].as_object().filter(|all| !all.is_empty())?;
            Some(all.iter().map(|(name, one)| (name.clone(), shape(one))).collect::<Map<_, _>>())
        };
        let mut essay = json!({
            "date": local_date(row.try_get(0)?, who.zone),
            "question": bank::writing(&question).map_or(&*question, |question| &question.title),
            "status": row.try_get::<_, String>(2)?,
            "words": row.try_get::<_, String>(3)?.split_whitespace().count(),
            "summary": found["summary"],
            "mistakes": listed("corrections").len(),
        });
        if found["rubric"] == "ielts" {
            essay["ielts_band"] = found["band"].clone();
            essay["criteria"] = json!(criteria(&|one| json!({"band": one["band"], "next_band": one["next_band"]})));
        } else {
            essay["level"] = found["cefr_level"].clone();
            essay["overall"] = found["overall"].clone();
            essay["scores"] = json!(criteria(&|one| one["score"].clone()));
            essay["improve"] = listed("improvements").iter().take(3).cloned().collect();
        }
        essays.push(essay);
    }
    let total: i64 = rows.first().map_or(Ok(0), |row| row.try_get(5))?;
    Ok(json!({"essays": essays, "total": total}))
}

/// Recent speaking with its scores (0–100) and the main corrections.
pub async fn speaking(who: Learner<'_>, args: &Args) -> Result<Value> {
    const SQL: &str = "SELECT coalesce(s.completed_at, s.started_at), s.exercise_type,
            json_strip_nulls(json_build_object('overall', round(a.overall_score), 'pronunciation',
                round(a.pronunciation_score), 'fluency', round(a.fluency_score), 'vocabulary',
                round(a.vocabulary_score), 'grammar', round(a.grammar_score), 'coherence', round(a.coherence_score))),
            coalesce((SELECT json_agg(json_build_object('kind', f.category, 'said', f.original_text,
                'better', f.corrected_text, 'why', f.explanation))
                FROM (SELECT * FROM speaking_feedback_items WHERE assessment_id = a.id LIMIT 3) f), '[]'::json)
        FROM speaking_sessions s JOIN speaking_assessments a ON a.session_id = s.id
        WHERE s.user_id = $1 AND s.status = 'done' ORDER BY s.completed_at DESC LIMIT $2";
    let mut sessions = Vec::new();
    for row in &who.db.rows(SQL, &[&who.user.id, &limit(args, 3, 5)]).await? {
        sessions.push(json!({
            "date": local_date(row.try_get(0)?, who.zone),
            "exercise": row.try_get::<_, String>(1)?,
            "scores": row.try_get::<_, Value>(2)?,
            "corrections": row.try_get::<_, Value>(3)?,
        }));
    }
    Ok(json!({"sessions": sessions}))
}

pub async fn reading(who: Learner<'_>, args: &Args) -> Result<Value> {
    const SQL: &str = "SELECT reading_ref, max(sent_at), count(*), count(*) FILTER (WHERE correct), count(correct)
        FROM reading_answers WHERE user_id = $1 GROUP BY reading_ref ORDER BY 2 DESC LIMIT $2";
    let mut articles = Vec::new();
    for row in &who.db.rows(SQL, &[&who.user.id, &limit(args, 3, 5)]).await? {
        let (reference, last): (String, Timestamp) = (row.try_get(0)?, row.try_get(1)?);
        let (right, checked): (i64, i64) = (row.try_get(3)?, row.try_get(4)?);
        let article = bank::LIBRARY.get(&reference);
        articles.push(json!({
            "title": article.map_or(&reference, |article| &article.title),
            "level": article.map(|article| &article.level),
            "date": local_date(last, who.zone),
            "answers": row.try_get::<_, i64>(2)?,
            "choices_right": (checked > 0).then(|| format!("{right} of {checked}")),
        }));
    }
    Ok(json!({"articles": articles}))
}

/// Decks the learner's groups gave them: from which, by when, words left, and today's.
pub async fn assignments(cx: &Cx) -> Result<Value> {
    let shelf = Shelf::load(&cx.db, &cx.settings, &cx.user, cx.now, &cx.zone).await?;
    let given = shelf.given.iter().filter_map(|given| Some((given, shelf.deck(&given.deck_id).ok()?)));
    let told = given.map(|(given, deck)| {
        json!({
            "deck": deck.title,
            "group": given.group_name,
            "deadline": given.due_on,
            "words_left": deck.left(),
            "new_words_today": shelf.plan(deck).remaining,
        })
    });
    Ok(json!({"assignments": told.collect::<Vec<_>>()}))
}

/// A date's blocks, its kind of day, that day's change of plan, and the promise.
pub async fn calendar(who: Learner<'_>, args: &Args) -> Result<Value> {
    let today = who.today();
    let day = day_of(args.get("date"), today).unwrap_or(today);
    if between(today, day).abs() > BACK_DAYS {
        return Ok(json!({"error": format!("only {BACK_DAYS} days back or ahead")}));
    }
    let (promise, blocks, said) =
        together!(promise::of(who.db, who.user), coach::blocks_on(who, day), coach::said_on(who, day))?;
    let promised = promise.promised(day);
    let time = promise.time_on(day).filter(|_| promised);
    let blocks = blocks.iter().map(|block| {
        let (start, end) = (hhmm(block.start_minute.into()), hhmm(block.end_minute.into()));
        json!({"title": block.title, "kind": block.kind, "start": start, "end": end})
    });
    Ok(json!({
        "date": day,
        "weekday": day.strftime("%A").to_string(),
        "blocks": blocks.collect::<Vec<_>>(),
        "kind_of_day": said.day_type,
        "changed": said.mode,
        "promised": promised,
        "study_time": time.map(|(start, minutes)| format!("{}, {minutes} min", hhmm(start.into()))),
    }))
}

/// The last 7 days, or 30: what was done, and the promise.
pub async fn progress(who: Learner<'_>, args: &Args) -> Result<Value> {
    const SQL: &str = "SELECT
        (SELECT count(*) FROM learning_sessions WHERE user_id = $1 AND completed_at >= $2) AS lessons,
        (SELECT count(*) FROM writing_submissions WHERE user_id = $1 AND created_at >= $2) AS essays,
        (SELECT count(*) FROM speaking_sessions WHERE user_id = $1 AND completed_at >= $2) AS speaking,
        (SELECT count(DISTINCT reading_ref) FROM reading_answers WHERE user_id = $1 AND sent_at >= $2) AS articles,
        (SELECT count(*) FROM user_word_progress WHERE user_id = $1 AND first_recalled_at >= $2) AS words_learned,
        (SELECT count(*) FROM review_attempts WHERE user_id = $1 AND answered_at >= $2) AS reviews";
    let length = if args.get("period").is_some_and(|period| period == "month") { 30 } else { 7 };
    let today = who.today();
    let first = plus(today, 1 - length);
    let since = who.midnight(first);
    let (row, activity, promise) = together!(
        who.db.one(SQL, &[&who.user.id, &since]),
        Activity::since(who, since),
        promise::of(who.db, who.user),
    )?;
    let minutes = activity.minutes();
    let promised: Vec<Date> = (0..length).map(|n| plus(first, n)).filter(|day| promise.promised(*day)).collect();
    let mut told = json!({
        "period": format!("{first} to {today}"),
        "days_practised": minutes.len(),
        "minutes": minutes.values().sum::<i64>(),
        "promised_days": promised.len(),
        "promised_days_kept": promised.iter().filter(|day| minutes.contains_key(day)).count(),
    });
    for name in ["lessons", "essays", "speaking", "articles", "words_learned", "reviews"] {
        told[name] = row.try_get::<_, i64>(name)?.into();
    }
    Ok(told)
}
