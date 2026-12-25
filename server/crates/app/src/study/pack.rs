//! The study pack (ADR 0062): what a device needs to plan, schedule and check lessons by itself.
//! Rows that come by the hundred are arrays, to keep it small.

use super::pace;
use super::shelf::{Given, Pace, course_open, given, introduction, paces, studied};
use super::words::{Word, tag_of, tagged, word_columns};
use crate::me;
use axum::Router;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use slovar_core::days;
use slovar_kit::db::Row;
use slovar_kit::input::Query;
use slovar_kit::{App, At, Cx, Result, record, together};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().route("/api/study/pack", get(pack))
}

#[derive(Serialize)]
struct Pack {
    time_zone: String,
    course_open: bool,
    /// The course's ramp: on, and the learner's first day.
    ramp_enabled: bool,
    started_on: Option<Date>,
    decks: Vec<PackDeck>,
    words: Vec<Word>,
    progress: Vec<Progress>,
    ladder: Vec<Spelled>,
    introduced: Vec<Introduced>,
}

#[derive(Serialize)]
struct PackDeck {
    id: String,
    /// A level of the course, a deck I wrote, or one given to a group of mine.
    kind: &'static str,
    title: String,
    level: Option<String>,
    level_order: i32,
    /// The group that gave it, and its author (none once they left).
    group_name: Option<String>,
    author: Option<String>,
    word_ids: Vec<String>,
    pace: PackPace,
    /// Given to one of my groups: a course level then is open, whatever level I am on (ADR 0065).
    given: bool,
}

/// The device works out the day from these.
#[derive(Serialize)]
struct PackPace {
    daily_new: i64,
    due_on: Option<Date>,
    /// Extra new words for one day only.
    extra_day: Option<Date>,
    extra_words: i16,
}

record! {
    struct Studied {
        id: String,
        title: String,
        level: Option<String>,
        level_order: i32,
        kind: String,
        mine: bool,
        created_at: At,
        word_ids: Vec<String>,
    }
}

/// Word, FSRS state, step, stability, difficulty, due, last review, introduced, first recalled,
/// lapses.
#[derive(Serialize)]
struct Progress(String, i16, Option<i16>, Option<f64>, Option<f64>, At, Option<At>, At, Option<At>, i32);

/// Word, rung, due, last spelled.
#[derive(Serialize)]
struct Spelled(String, i16, At, At);

record! {
    /// New words met on a day of the learner's (today and yesterday) in one pace: `course` for the
    /// course's levels together, else a deck's id.
    #[derive(Serialize)]
    struct Introduced { scope: String, day: Date, words: i64 }
}

fn progress(row: &Row) -> Result<Progress> {
    Ok(Progress(
        row.try_get(0)?,
        row.try_get(1)?,
        row.try_get(2)?,
        row.try_get(3)?,
        row.try_get(4)?,
        row.try_get(5)?,
        row.try_get(6)?,
        row.try_get(7)?,
        row.try_get(8)?,
        row.try_get(9)?,
    ))
}

const DECKS: &str = concat!(
    "SELECT d.id, d.title, d.level, d.level_order, d.kind, d.owner_id IS NOT DISTINCT FROM $1 AS mine, d.created_at,
        ARRAY(SELECT w.word_id FROM deck_words w WHERE w.deck_id = d.id ORDER BY w.position) AS word_ids
    FROM decks d WHERE ",
    studied!()
);
const WORDS: &str = concat!(
    "SELECT ",
    word_columns!(),
    " FROM words w WHERE EXISTS (SELECT 1 FROM deck_words x JOIN decks d ON d.id = x.deck_id WHERE x.word_id = w.id AND ",
    studied!(),
    ") ORDER BY w.id"
);
const PROGRESS: &str = "SELECT word_id, fsrs_state, fsrs_step, stability, difficulty, due_at, last_reviewed_at,
        introduced_at, first_recalled_at, lapses
    FROM user_word_progress WHERE user_id = $1 ORDER BY word_id";
const LADDER: &str =
    "SELECT word_id, rung, due_at, last_spelled_at FROM spelling_progress WHERE user_id = $1 ORDER BY word_id";
const INTRODUCED: &str = concat!(
    "SELECT CASE WHEN d.kind = 'course' THEN 'course' ELSE d.id END AS scope,
        (r.answered_at AT TIME ZONE $3::text)::date AS day, count(*) AS words
    FROM review_attempts r JOIN learning_sessions s ON s.id = r.session_id JOIN decks d ON d.id = s.deck_id
    WHERE r.user_id = $1 AND r.answered_at >= $2 AND ",
    introduction!(),
    " GROUP BY 1, 2 ORDER BY 1, 2"
);
/// The server has seen this device now: answers it gives from here on are dated after this.
const CONTACT: &str = "INSERT INTO sync_devices AS d (user_id, device_id, last_contact_at) VALUES ($1, $2, $3)
    ON CONFLICT (user_id, device_id) DO UPDATE SET last_contact_at = greatest(d.last_contact_at, excluded.last_contact_at)";

#[derive(Deserialize)]
struct Asked {
    device_id: Uuid,
}

/// Everything this device needs to study by itself, tagged with its content: «not modified» when
/// nothing changed.
async fn pack(mut cx: Cx, headers: HeaderMap, Query(asked): Query<Asked>) -> Result<Response> {
    // Its days are the ones its answers will be counted in.
    me::remember_zone(&mut cx).await?;
    let (db, user) = (&cx.db, &cx.user);
    let zone = user.zone();
    let zone_name = zone.iana_name().unwrap_or("UTC").to_owned();
    let today = days::local_date(cx.now, &zone);
    let since = At(days::day_bounds(days::plus(today, -1), &zone).0);
    let (open, now) = (course_open(&cx.settings, user), At(cx.now));
    let (decks, given, paces, words, progress, ladder, introduced, _) = together!(
        db.all::<Studied>(DECKS, &[&user.id, &open]),
        given(db, &cx.settings, user),
        paces(db, user),
        db.all::<Word>(WORDS, &[&user.id, &open]),
        async { db.rows(PROGRESS, &[&user.id]).await?.iter().map(progress).collect::<Result<Vec<_>>>() },
        async {
            let rows = db.rows(LADDER, &[&user.id]).await?;
            let spelled = |row: &Row| Ok(Spelled(row.try_get(0)?, row.try_get(1)?, row.try_get(2)?, row.try_get(3)?));
            rows.iter().map(spelled).collect::<Result<Vec<_>>>()
        },
        db.all::<Introduced>(INTRODUCED, &[&user.id, &since, &zone_name]),
        db.run(CONTACT, &[&user.id, &asked.device_id, &now]),
    )?;
    let course_pace = pace::target_of(user);
    let pack = Pack {
        time_zone: zone_name,
        course_open: open,
        ramp_enabled: user.ramp_enabled,
        started_on: user.onboarded_at.map(|at| days::local_date(at, &zone)),
        decks: ordered(decks, &given)
            .into_iter()
            .map(|(deck, given)| {
                let pace = packed(paces.get(&deck.id), deck.kind == "course", course_pace, given);
                deck_of(deck, given, pace)
            })
            .collect(),
        words,
        progress,
        ladder,
        introduced,
    };
    let body = axum::body::Bytes::from(serde_json::to_vec(&pack)?);
    let tag = tag_of(&body)?;
    Ok(tagged(&headers, body, tag))
}

/// The course's levels in order, my own decks, then those given to my groups.
fn ordered(decks: Vec<Studied>, given: &[Given]) -> Vec<(Studied, Option<&Given>)> {
    let place = |deck: &Studied| given.iter().position(|given| given.deck_id == deck.id);
    let mut decks: Vec<_> = decks.into_iter().map(|deck| (place(&deck), deck)).collect();
    decks.sort_by_cached_key(|(place, deck)| match () {
        () if deck.kind == "course" => (0, deck.level_order.into(), None, deck.id.clone()),
        () if deck.mine => (1, 0, Some(deck.created_at), deck.id.clone()),
        () => (2, place.map_or(i64::MAX, |place| place as i64), None, deck.id.clone()),
    });
    decks.into_iter().map(|(place, deck)| (deck, place.map(|place| &given[place]))).collect()
}

fn packed(own: Option<&Pace>, course: bool, course_pace: i64, given: Option<&Given>) -> PackPace {
    let extra = own.and_then(|pace| pace.extra_words).unwrap_or(0);
    PackPace {
        daily_new: own.and_then(|pace| pace.daily_new).filter(|_| !course).map_or(course_pace, i64::from),
        due_on: given.and_then(|given| given.due_on),
        extra_day: own.and_then(|pace| pace.extra_day).filter(|_| extra > 0),
        extra_words: extra,
    }
}

fn deck_of(deck: Studied, given: Option<&Given>, pace: PackPace) -> PackDeck {
    let kind = if deck.kind == "course" {
        "course"
    } else if deck.mine {
        "mine"
    } else {
        "group"
    };
    PackDeck {
        kind,
        // A level of the course given to my group says which group, as a group's deck does.
        group_name: given.filter(|_| kind != "mine").map(|given| given.group_name.clone()),
        author: given.filter(|_| kind == "group").and_then(|given| given.author.clone()),
        given: given.is_some(),
        id: deck.id,
        title: deck.title,
        level: deck.level,
        level_order: deck.level_order,
        word_ids: deck.word_ids,
        pace,
    }
}
