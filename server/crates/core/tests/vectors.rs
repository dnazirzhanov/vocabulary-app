//! The rules against the cases the Python server and the device's engine share.
#![allow(clippy::unwrap_used)]

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use rand::{SeedableRng, rngs::SmallRng};
use serde_json::Value;
use slovar_core::{days, fsrs, ladder, lesson, pace, spelling};

fn cases() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../web/src/study/vectors.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}
fn ms(value: &Value) -> Timestamp {
    Timestamp::from_millisecond(value.as_i64().unwrap()).unwrap()
}
fn zone(value: &Value) -> TimeZone {
    days::zone(value.as_str().unwrap()).unwrap()
}
fn date(value: &Value) -> Date {
    value.as_str().unwrap().parse().unwrap()
}
fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect()
}
fn list<'a>(all: &'a Value, key: &str) -> &'a Vec<Value> {
    let list = all[key].as_array().unwrap();
    assert!(list.len() > 5, "no cases for {key}");
    list
}

fn card(value: &Value) -> Option<fsrs::Card> {
    (!value.is_null()).then(|| fsrs::Card {
        state: value[0].as_i64().unwrap() as i16,
        step: value[1].as_i64().map(|s| s as i16),
        stability: value[2].as_f64(),
        difficulty: value[3].as_f64(),
        due_at: ms(&value[4]),
        last_reviewed_at: (!value[5].is_null()).then(|| ms(&value[5])),
    })
}

fn close(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= 1e-9 * b.abs().max(1.0),
        (a, b) => a.is_none() && b.is_none(),
    }
}

#[test]
fn schedules() {
    let all = cases();
    for case in list(&all, "schedules") {
        let (before, now, zone) = (card(&case[0]), ms(&case[2]), zone(&case[3]));
        let after = fsrs::review(before.as_ref(), case[1].as_i64().unwrap() as i16, now, &zone);
        let want = card(&case[4]).unwrap();
        assert_eq!((after.state, after.step, after.due_at), (want.state, want.step, want.due_at), "{case}");
        assert!(close(after.stability, want.stability) && close(after.difficulty, want.difficulty), "{case}");
        assert_eq!(serde_json::json!(fsrs::previews(before.as_ref(), now, &zone)), case[5], "{case}");
    }
    for case in list(&all, "intervals") {
        assert_eq!(fsrs::interval(case[0].as_f64().unwrap()), case[1].as_i64().unwrap(), "{case}");
    }
}

#[test]
fn learners_days() {
    for case in list(&cases(), "days") {
        let (moment, zone) = (ms(&case[0]), zone(&case[1]));
        let (day, calendar) = (days::study_day(moment, &zone), days::local_date(moment, &zone));
        assert_eq!((day, calendar), (date(&case[2]), date(&case[3])), "{case}");
        assert_eq!(days::day_start(day, &zone), ms(&case[4]), "{case}");
        assert_eq!(days::day_bounds(calendar, &zone), (ms(&case[5]), ms(&case[6])), "{case}");
    }
}

#[test]
fn queues() {
    for case in list(&cases(), "queues") {
        let read = |value: &Value| -> Vec<(String, String, bool)> {
            let steps = value.as_array().unwrap().iter();
            steps
                .map(|s| (s[0].as_str().unwrap().into(), s[1].as_str().unwrap().into(), s[2].as_bool().unwrap()))
                .collect()
        };
        let mut plan: Vec<_> = read(&case[0])
            .into_iter()
            .map(|(id, word_id, new)| lesson::Step {
                id,
                kind: lesson::Kind::Card,
                word_id,
                new,
                tiles: None,
                hint: None,
            })
            .collect();
        let place = lesson::requeue(&mut plan, case[1].as_u64().unwrap() as usize, case[2].as_str().unwrap());
        assert_eq!(place.is_none(), case[3].is_null(), "{case}");
        if place.is_some() {
            let got: Vec<_> = plan.into_iter().map(|s| (s.id, s.word_id, s.new)).collect();
            assert_eq!(got, read(&case[3]), "{case}");
        }
    }
}

#[test]
fn paces() {
    for case in list(&cases(), "paces") {
        let int = |n: usize| case[n].as_i64().unwrap();
        let day = |n: usize| (!case[n].is_null()).then(|| date(&case[n]));
        let today = date(&case[3]);
        let ramp_week = pace::ramp_week(int(0), case[1].as_bool().unwrap(), day(2), today);
        assert_eq!(ramp_week, case[4].as_i64(), "{case}");
        let share = day(6).map_or(0, |due| pace::deadline_share(int(5), today, due));
        assert_eq!(share, int(7), "{case}");
        let plan = pace::plan_day(pace::Day {
            target: int(0),
            ramp_week,
            new_today: int(8),
            due: int(9),
            deadline: day(6),
            share,
            extra: int(10),
        });
        let got =
            serde_json::json!([plan.goal, plan.remaining, plan.next_lesson_size, plan.bonus, plan.blocked_by_reviews]);
        assert_eq!(got, case[11], "{case}");
    }
}

#[test]
fn spelling_ladder() {
    let all = cases();
    let spelled = |value: &Value| {
        (!value.is_null()).then(|| ladder::Spelled {
            rung: value[0].as_i64().unwrap() as i16,
            due_at: ms(&value[1]),
            last_spelled_at: ms(&value[2]),
        })
    };
    for case in list(&all["ladder"], "steps") {
        let after =
            ladder::after(spelled(&case[0]).as_ref(), case[1].as_bool().unwrap(), ms(&case[2]), &zone(&case[3]));
        assert_eq!(Some(after), spelled(&case[4]), "{case}");
    }
    let mut rng = SmallRng::seed_from_u64(1);
    for case in list(&all["ladder"], "picks") {
        let mut words = ladder::Words {
            met: strings(&case[0]),
            today: strings(&case[1]),
            deck: strings(&case[2]),
            today_start: ms(&case[4]),
            ..Default::default()
        };
        for row in case[3].as_array().unwrap() {
            let word = row[0].as_str().unwrap().to_owned();
            words.ladder_order.push(word.clone());
            let at = ladder::Spelled {
                rung: row[1].as_i64().unwrap() as i16,
                due_at: ms(&row[2]),
                last_spelled_at: ms(&row[3]),
            };
            words.ladder.insert(word, at);
        }
        let (now, mode) = (ms(&case[5]), serde_json::from_value(case[6].clone()).unwrap());
        assert_eq!(words.pick(mode, case[7].as_u64().unwrap() as usize, now, &mut rng), strings(&case[8]), "{case}");
        let seen = words.overview(now);
        let got = serde_json::json!([
            seen.ready,
            seen.due,
            seen.today,
            seen.today_left,
            seen.hard,
            seen.known,
            seen.met,
            seen.words
        ]);
        assert_eq!(got, case[9], "{case}");
    }
    for case in list(&all["ladder"], "words") {
        let text = case[0].as_str().unwrap();
        assert_eq!(spelling::normalize(text), case[1].as_str().unwrap());
        assert_eq!(spelling::letters(text), case[2].as_str().unwrap());
        assert_eq!(serde_json::json!(spelling::separators(text)), case[3]);
    }
}

#[test]
fn tiles_hold_the_word_and_never_spell_it() {
    let mut rng = SmallRng::seed_from_u64(7);
    for word in ["house", "abc", "a", "mother-in-law", "the quick brown fox jumps"] {
        let bank = spelling::tiles(word, &mut rng);
        let letters = spelling::letters(word);
        assert!(bank.len() >= 15 && bank.len() >= letters.len() + 4);
        for letter in letters.chars() {
            let needed = letters.matches(letter).count();
            assert_eq!(bank.iter().filter(|tile| tile.starts_with(letter)).count(), needed, "{word}: {letter}");
        }
        assert!(letters.len() < 2 || !bank.concat().contains(&letters), "{word} is spelled by its bank");
    }
}
