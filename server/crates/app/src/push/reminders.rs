//! What is sent and when (ADR 0042): at most twice a day, by each learner's own clock. In the
//! morning, one notification with what they chose of: today's promise, their group's last finished
//! day, a deck due today. At their study time (else 17:00), one only if today is still open.
//! Counts only, never names: a lock screen can be read by anyone. With nothing to say, nothing is
//! sent.
//!
//! The scheduler asks every hour. The server turns its UTC moment into each learner's local time on
//! every run, so daylight saving and half-hour zones need nothing special; a learner whose zone
//! isn't known gets nothing rather than something at the wrong hour.

use super::send::{self, Device};
use super::unavailable;
use crate::locale::{Texts, texts};
use crate::promise;
use crate::study::shelf::Shelf;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use serde_json::json;
use slovar_core::days::{local_date, midnight, plus, zone};
use slovar_core::groups::standing;
use slovar_core::promise::{Days, Promise, TodayState, done};
use slovar_kit::auth::User;
use slovar_kit::{App, At, Db, Result, Settings, log, record, together};
use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Local minutes: a scheduler can run late, so each has room to catch up.
const MORNING: Range<i16> = 8 * 60..10 * 60;
const AFTERNOON: Range<i16> = 17 * 60..20 * 60;
/// A push service may not know a brand-new device for a moment: not gone yet.
const SETTLING: SignedDuration = SignedDuration::from_hours(1);

#[derive(Serialize)]
pub struct Sent {
    sent: usize,
    finished: bool,
}

record! {
    struct Phone {
        id: Uuid,
        endpoint: String,
        p256dh: String,
        auth: String,
        created_at: At,
        last_sent_on: Option<Date>,
        last_morning_on: Option<Date>,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Which {
    Morning,
    Second,
}

struct Reminder {
    title: &'static str,
    body: String,
}

/// Whatever each learner is due, once per local date. Gone devices are forgotten; a failed send is
/// tried next hour. Saved learner by learner, so stopping halfway never sends anything twice.
pub async fn send_all(app: &App, now: Timestamp) -> Result<Sent> {
    const SQL: &str = "SELECT u.*, p.id AS phone, p.endpoint, p.p256dh, p.auth, p.created_at AS since,
            p.last_sent_on, p.last_morning_on
        FROM push_subscriptions p JOIN users u ON u.id = p.user_id WHERE u.time_zone IS NOT NULL ORDER BY u.id";
    let started = Instant::now();
    let settings = app.settings();
    let longest = Duration::from_secs(settings.scheduled_work_seconds);
    if settings.vapid_private_key.is_none() && settings.push_url.is_none() {
        return Err(unavailable());
    }
    let mut db = app.db().await?;
    let mut learners: Vec<(User, Vec<Phone>)> = Vec::new();
    for row in db.rows(SQL, &[]).await? {
        let phone = Phone {
            id: row.try_get("phone")?,
            endpoint: row.try_get("endpoint")?,
            p256dh: row.try_get("p256dh")?,
            auth: row.try_get("auth")?,
            created_at: row.try_get("since")?,
            last_sent_on: row.try_get("last_sent_on")?,
            last_morning_on: row.try_get("last_morning_on")?,
        };
        match learners.last_mut().filter(|(user, _)| user.id == row.get::<_, Uuid>("id")) {
            Some((_, phones)) => phones.push(phone),
            None => learners.push((User::from_row(&row), vec![phone])),
        }
    }
    let promised: Vec<(Uuid, i16)> = learners.iter().map(|(user, _)| (user.id, user.study_days_per_week)).collect();
    let promises = promise::load(&db, &promised).await?;
    let mut sent = 0;
    for (user, mut phones) in learners {
        let Some(zone) = user.time_zone.as_deref().and_then(zone) else { continue };
        let Some(promise) = promises.get(&user.id) else { continue };
        let local = zone.to_datetime(now);
        let today = local.date();
        let Some(which) = due(promise, today, i16::from(local.hour()) * 60 + i16::from(local.minute())) else {
            continue;
        };
        phones.retain(|phone| {
            let last = if which == Which::Morning { phone.last_morning_on } else { phone.last_sent_on };
            last != Some(today)
        });
        if phones.is_empty() {
            continue;
        }
        if started.elapsed() > longest {
            return Ok(Sent { sent, finished: false });
        }
        let day = Day { db: &db, settings: &settings, user: &user, promise, now, zone, today };
        let reminder = match which {
            Which::Morning => day.morning().await?,
            Which::Second => day.second().await?,
        };
        let Some(reminder) = reminder else { continue };
        let language = user.ui_language.as_deref().unwrap_or("ru");
        let payload = json!({"title": reminder.title, "body": reminder.body, "url": "/", "lang": language}).to_string();
        // The connection isn't kept while push services answer.
        db.let_go();
        let answers = futures_util::future::join_all(phones.iter().map(|phone| {
            let device = Device { endpoint: &phone.endpoint, p256dh: &phone.p256dh, auth: &phone.auth };
            let (app, settings, payload) = (app, &settings, &payload);
            async move { send::send(app, settings, &device, payload).await }
        }))
        .await;
        db.take_again(&app.pool).await?;
        let (mut reached, mut gone) = (Vec::new(), Vec::new());
        for (phone, answer) in phones.iter().zip(answers) {
            match answer {
                Ok(true) => reached.push(phone.id),
                Ok(false) if now.duration_since(phone.created_at.0) > SETTLING => gone.push(phone.id),
                Ok(false) => {}
                // A push service is down: the next hour tries again.
                Err(error) => log::warn("reminder not sent", &[("detail", error.detail().into())]),
            }
        }
        sent += reached.len();
        let mark = match which {
            Which::Morning => "UPDATE push_subscriptions SET last_morning_on = $2 WHERE id = ANY($1)",
            Which::Second => "UPDATE push_subscriptions SET last_sent_on = $2 WHERE id = ANY($1)",
        };
        together!(
            db.run(mark, &[&reached, &today]),
            db.run("DELETE FROM push_subscriptions WHERE id = ANY($1)", &[&gone]),
        )?;
    }
    Ok(Sent { sent, finished: true })
}

/// The day's second reminder comes at the learner's own study time when they promised one
/// (ADR 0071). A morning study time is reminded of instead of the morning note, never as well.
fn due(promise: &Promise, today: Date, minute: i16) -> Option<Which> {
    let second = promise.time_on(today).map_or(AFTERNOON, |(start, _)| start..start + 60);
    let morning_free = second.end <= MORNING.start || second.start >= MORNING.end;
    match () {
        () if MORNING.contains(&minute) && morning_free => Some(Which::Morning),
        () if second.contains(&minute) => Some(Which::Second),
        () => None,
    }
}

/// Today's words in one deck with a deadline still ahead (or today).
struct Words {
    title: String,
    count: i64,
    due_on: Date,
}

/// One learner's day, and what there is to say about it.
struct Day<'a> {
    db: &'a Db,
    settings: &'a Settings,
    user: &'a User,
    promise: &'a Promise,
    now: Timestamp,
    zone: TimeZone,
    today: Date,
}

impl Day<'_> {
    fn texts(&self) -> &'static Texts {
        texts(self.user.ui_language.as_deref())
    }

    async fn studied(&self) -> Result<Days> {
        let since = midnight(plus(self.today, -1), &self.zone);
        let mut found = promise::days(self.db, &[self.user.id], since, Some(&self.zone)).await?;
        Ok(found.remove(&self.user.id).unwrap_or_default())
    }

    async fn words(&self) -> Result<Vec<Words>> {
        if !self.user.notify_deadline {
            return Ok(Vec::new());
        }
        let shelf = Shelf::load(self.db, self.settings, self.user, self.now, &self.zone).await?;
        let due = shelf.given.iter().filter_map(|given| {
            let due_on = given.due_on.filter(|due_on| *due_on >= self.today)?;
            let deck = shelf.deck(&given.deck_id).ok()?;
            let count = shelf.plan(deck).remaining.min(deck.left());
            (count > 0).then(|| Words { title: deck.title.clone(), count, due_on })
        });
        Ok(due.collect())
    }

    fn words_line(&self, words: &[Words]) -> Option<String> {
        let texts = self.texts();
        match words {
            [] => None,
            [one] if one.due_on == self.today => Some((texts.left_in_deck)(&(texts.words)(one.count), &one.title)),
            [one] => Some((texts.today_for_deadline)(&(texts.words)(one.count), &one.title, &(texts.day)(one.due_on))),
            many => {
                let titles: Vec<String> = many.iter().map(|deck| (texts.quoted)(&deck.title)).collect();
                let count = many.iter().map(|deck| deck.count).sum();
                Some((texts.today_in_decks)(&(texts.words)(count), &titles.join(", ")))
            }
        }
    }

    /// Decks due today, and where the learner stands: their own words, nobody else's (ADR 0054).
    async fn deadlines(&self) -> Result<Vec<String>> {
        const SQL: &str = "SELECT d.title, d.owner_id = $1 IS TRUE AS mine, a.assigned_at, g.time_zone,
                (SELECT count(*) FROM deck_words w WHERE w.deck_id = d.id) AS words,
                (SELECT count(*) FROM deck_words w JOIN user_word_progress p ON p.word_id = w.word_id AND p.user_id = $1
                    WHERE w.deck_id = d.id) AS met
            FROM group_members m JOIN groups g ON g.id = m.group_id
            JOIN deck_assignments a ON a.group_id = g.id AND a.removed_at IS NULL AND a.due_on = $2
            JOIN decks d ON d.id = a.deck_id
            WHERE m.user_id = $1 ORDER BY m.joined_at, g.id, a.assigned_at";
        if !self.user.notify_deadline {
            return Ok(Vec::new());
        }
        let texts = self.texts();
        let line = |row: &slovar_kit::db::Row| -> Result<String> {
            let title: &str = row.try_get("title")?;
            if row.try_get("mine")? {
                return Ok((texts.deadline_today)(title));
            }
            let zone = zone(row.try_get("time_zone")?).unwrap_or(TimeZone::UTC);
            let given_on = local_date(row.try_get::<_, At>("assigned_at")?.0, &zone);
            let (met, words) = (row.try_get("met")?, row.try_get("words")?);
            let stands = standing(met, words, given_on, self.today, local_date(self.now, &zone));
            Ok(match stands.behind {
                0 => (texts.deadline_ready)(title),
                behind => (texts.deadline_left)(title, &(texts.words)(behind)),
            })
        };
        self.db.rows(SQL, &[&self.user.id, &self.today]).await?.iter().map(line).collect()
    }

    /// The last finished day of the group they joined first, in the group's own zone (ADR 0039):
    /// a count, or `None` when nobody had promised it. By date if it isn't this reader's yesterday.
    async fn report(&self) -> Result<Option<String>> {
        const SQL: &str = "SELECT g.name, g.time_zone, m.user_id, m.joined_at, u.study_days_per_week
            FROM group_members m JOIN groups g ON g.id = m.group_id JOIN users u ON u.id = m.user_id
            WHERE g.id = (SELECT group_id FROM group_members WHERE user_id = $1 ORDER BY joined_at, group_id LIMIT 1)";
        if !self.user.notify_report {
            return Ok(None);
        }
        let rows = self.db.rows(SQL, &[&self.user.id]).await?;
        let Some(first) = rows.first() else { return Ok(None) };
        let (group, zone): (&str, _) = (first.try_get("name")?, zone(first.try_get("time_zone")?));
        let zone = zone.unwrap_or(TimeZone::UTC);
        let day = plus(local_date(self.now, &zone), -1);
        let mut members: Vec<(Uuid, i16)> = Vec::new();
        for row in &rows {
            // The day after joining is the first that counts.
            if local_date(row.try_get::<_, At>("joined_at")?.0, &zone) < day {
                members.push((row.try_get("user_id")?, row.try_get("study_days_per_week")?));
            }
        }
        let ids: Vec<Uuid> = members.iter().map(|(id, _)| *id).collect();
        let (promises, studied): (_, HashMap<Uuid, Days>) = together!(
            promise::load(self.db, &members),
            promise::days(self.db, &ids, midnight(day, &zone), Some(&zone)),
        )?;
        let counted = || ids.iter().filter(|id| promises.get(id).is_some_and(|promise| promise.promised(day)));
        let kept = counted().filter(|id| studied.get(id).is_some_and(|days| done(days, day))).count();
        let texts = self.texts();
        Ok(match counted().count() {
            0 => None,
            all if day == plus(self.today, -1) => Some((texts.report_yesterday)(group, kept, all)),
            all => Some((texts.report_on)(&(texts.day)(day), group, kept, all)),
        })
    }

    /// One notification with what the learner chose, or `None` with nothing to say.
    async fn morning(&self) -> Result<Option<Reminder>> {
        let texts = self.texts();
        let (studied, deadlines, words, report) =
            together!(self.studied(), self.deadlines(), self.words(), self.report())?;
        let promised =
            self.user.notify_morning && self.promise.today_state(&studied, self.today) == TodayState::Pending;
        // One due today is already said.
        let words: Vec<Words> = words.into_iter().filter(|deck| deck.due_on != self.today).collect();
        let title = match () {
            () if promised => texts.study_day,
            () if !deadlines.is_empty() => texts.deadline_title,
            () if !words.is_empty() => texts.words_title,
            () if report.is_some() => texts.report_title,
            () => return Ok(None),
        };
        let lines: Vec<String> = deadlines.into_iter().chain(self.words_line(&words)).chain(report).collect();
        let body = if lines.is_empty() { texts.lesson_waits.to_owned() } else { lines.join(" ") };
        Ok(Some(Reminder { title, body }))
    }

    /// Only if today is still open: the promise not done yet, or words left for a deadline.
    async fn second(&self) -> Result<Option<Reminder>> {
        const SICK: &str = "SELECT date FROM mentor_day_types WHERE user_id = $1 AND date = ANY($2) AND type = 'sick'";
        if !self.user.notify_afternoon {
            return Ok(None);
        }
        let texts = self.texts();
        let yesterday = plus(self.today, -1);
        let days = [self.today, yesterday];
        let (sick, studied, words) =
            together!(self.db.column::<Date>(SICK, &[&self.user.id, &&days[..]]), self.studied(), self.words())?;
        if sick.contains(&self.today) {
            return Ok(None); // a sick day asks nothing (ADR 0076)
        }
        let line = self.words_line(&words);
        if self.promise.today_state(&studied, self.today) == TodayState::Pending {
            let missed = self.promise.promised(yesterday) && !done(&studied, yesterday) && !sick.contains(&yesterday);
            let otherwise = if missed { texts.never_twice } else { texts.still_time };
            return Ok(Some(Reminder { title: texts.not_yet_title, body: line.unwrap_or_else(|| otherwise.into()) }));
        }
        let due_today = words.first().is_some_and(|deck| deck.due_on == self.today);
        let title = if due_today { texts.deadline_title } else { texts.words_title };
        Ok(line.map(|body| Reminder { title, body }))
    }
}
