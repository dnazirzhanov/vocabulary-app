//! The coach changes the calendar itself (ADR 0083): what the learner says about their week or a
//! day is saved at once, and the card in the chat can undo it. Only the learner's own blocks.
//!
//! - A block that runs past midnight (sleep 23:00–07:00) is saved as two: until midnight on its
//!   days, and from midnight on the days after.
//! - A new block replaces an existing repeating one with the same title on the same days when their
//!   times overlap, so saying the week again never doubles it. Its other days are kept.
//! - Removing a block by its title takes it off the given days (all, if none are given).

use super::{Block, Kind, weekday_mask};
use jiff::civil::Date;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use slovar_core::promise::weekdays_of;
use slovar_kit::db::Param;
use slovar_kit::input::{Int, Text};
use slovar_kit::{At, Cx, Result, record, together};
use uuid::Uuid;

const ALL_DAYS: i16 = 0b111_1111;
const MIDNIGHT: i16 = 1440;

/// A block as the learner's calendar shows it on the card.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Shown {
    pub title: String,
    pub kind: String,
    pub weekdays: Vec<i16>,
    pub start_minute: i16,
    pub end_minute: i16,
    pub on_date: Option<Date>,
}

/// A block as it was before a change.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Before {
    id: Uuid,
    title: Text<1, 80>,
    kind: Kind,
    weekdays: Int<1, 127>,
    start_minute: Int<0, 1439>,
    end_minute: Int<1, 1440>,
    #[serde(default)]
    on_date: Option<Date>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Skipped {
    pub event_id: Uuid,
    pub date: Date,
}

/// Undo: delete these, put these back as they were, and take these skips off again.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Undo {
    #[serde(default, deserialize_with = "forty")]
    pub created: Vec<Uuid>,
    #[serde(default, deserialize_with = "forty")]
    pub before: Vec<Before>,
    #[serde(default, deserialize_with = "forty")]
    pub skips: Vec<Skipped>,
}

fn forty<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<Vec<T>, D::Error> {
    let all = Vec::<T>::deserialize(from)?;
    if all.len() > 40 { Err(D::Error::custom("at most 40")) } else { Ok(all) }
}

/// What a change did, and what undoing it needs.
#[derive(Debug, Default)]
pub struct Edit {
    pub added: Vec<Shown>,
    pub removed: Vec<Shown>,
    pub undo: Undo,
}

record! {
    #[derive(Clone, Debug)]
    pub struct Event {
        pub id: Uuid,
        pub title: String,
        pub kind: String,
        pub weekdays: i16,
        pub start_minute: i16,
        pub end_minute: i16,
    }
}

impl Event {
    fn shown(&self, weekdays: i16, on_date: Option<Date>) -> Shown {
        Shown {
            title: self.title.clone(),
            kind: self.kind.clone(),
            weekdays: weekdays_of(weekdays),
            start_minute: self.start_minute,
            end_minute: self.end_minute,
            on_date,
        }
    }

    fn before(&self) -> Before {
        let int = |value: i16| value.into();
        Before {
            id: self.id,
            title: Text::cut(&self.title),
            kind: Kind::of(&self.kind),
            weekdays: Int(int(self.weekdays)),
            start_minute: Int(int(self.start_minute)),
            end_minute: Int(int(self.end_minute)),
            on_date: None,
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    plain(a) == plain(b)
}

/// 23:00–07:00 is 23:00–24:00 on its days and 00:00–07:00 on the days after. A one-off past
/// midnight keeps its evening: the morning is another day's business.
fn split_overnight(block: Block) -> Vec<Block> {
    if block.end > block.start {
        return vec![block];
    }
    let evening = Block { end: MIDNIGHT, ..block.clone() };
    if block.on_date.is_some() {
        return vec![evening];
    }
    let after = (block.weekdays << 1 | block.weekdays >> 6) & ALL_DAYS;
    let morning = Block { start: 0, weekdays: after, ..block.clone() };
    let evening = (block.start < MIDNIGHT).then_some(evening);
    evening.into_iter().chain((block.end > 0).then_some(morning)).collect()
}

/// What changes in the learner's repeating blocks, worked out in memory and written at once.
struct Week {
    /// Only blocks that were there before this change: its own new ones never replace each other
    /// (sleep's two halves share a title).
    events: Vec<Event>,
    changed: Vec<Uuid>,
    edit: Edit,
}

impl Week {
    /// Takes some weekdays off a block; one with none left goes.
    fn take_days(&mut self, which: impl Fn(&Event) -> bool, days: i16) {
        for event in self.events.iter_mut().filter(|event| which(event)) {
            let taken = event.weekdays & days;
            if taken == 0 {
                continue;
            }
            self.edit.undo.before.push(event.before());
            self.edit.removed.push(event.shown(taken, None));
            self.changed.push(event.id);
            event.weekdays &= !days;
        }
    }
}

/// Removes, then adds, all or nothing.
pub async fn apply(cx: &Cx, add: Vec<Block>, remove: &[(String, i16)]) -> Result<Edit> {
    const MINE: &str = "SELECT id, title, kind, weekdays, start_minute, end_minute FROM schedule_events
        WHERE user_id = $1 AND on_date IS NULL ORDER BY start_minute";
    let events = cx.db.all::<Event>(MINE, &[&cx.user.id]).await?;
    let mut week = Week { events, changed: Vec::new(), edit: Edit::default() };
    for (title, days) in remove {
        week.take_days(|event| same(&event.title, title), if *days == 0 { ALL_DAYS } else { *days });
    }
    let new: Vec<(Uuid, Block)> =
        add.into_iter().flat_map(split_overnight).map(|block| (Uuid::new_v4(), block)).collect();
    for (id, block) in &new {
        let weekdays = block.on_date.map_or(block.weekdays, weekday_mask);
        if block.on_date.is_none() {
            let overlaps = |event: &Event| event.start_minute < block.end && block.start < event.end_minute;
            week.take_days(|event| same(&event.title, &block.title) && overlaps(event), block.weekdays);
        }
        week.edit.undo.created.push(*id);
        week.edit.added.push(Shown {
            title: block.title.to_string(),
            kind: block.kind.code().into(),
            weekdays: weekdays_of(weekdays),
            start_minute: block.start,
            end_minute: block.end,
            on_date: block.on_date,
        });
    }
    let (gone, kept): (Vec<&Event>, Vec<&Event>) =
        week.events.iter().filter(|event| week.changed.contains(&event.id)).partition(|event| event.weekdays == 0);
    let gone: Vec<Uuid> = gone.iter().map(|event| event.id).collect();
    let (ids, masks): (Vec<Uuid>, Vec<i16>) = kept.iter().map(|event| (event.id, event.weekdays)).unzip();
    const LESS: &str = "UPDATE schedule_events e SET weekdays = n.weekdays, updated_at = $3
        FROM unnest($1::uuid[], $2::int2[]) AS n(id, weekdays) WHERE e.id = n.id";
    const ADD: &str = "INSERT INTO schedule_events
            (id, user_id, title, kind, weekdays, start_minute, end_minute, on_date, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)";
    let (db, now, me) = (&cx.db, At(cx.now), cx.user.id);
    let insert = |(id, block): &(Uuid, Block)| {
        let (id, title, kind) = (*id, block.title.clone(), block.kind.code());
        let (weekdays, start, end, on) =
            (block.on_date.map_or(block.weekdays, weekday_mask), block.start, block.end, block.on_date);
        async move {
            let params: [Param<'_>; 9] = [&id, &me, &&*title, &kind, &weekdays, &start, &end, &on, &now];
            db.run(ADD, &params).await
        }
    };
    db.begin();
    together!(
        db.run("DELETE FROM schedule_events WHERE id = ANY($1)", &[&gone]),
        db.run(LESS, &[&ids, &masks, &now]),
        futures_util::future::try_join_all(new.iter().map(insert)),
    )?;
    db.commit().await?;
    Ok(week.edit)
}

/// Repeating blocks off on one date («завтра нет школы»).
pub async fn skip(cx: &Cx, day: Date, events: &[Uuid]) -> Result<Edit> {
    const SQL: &str = "WITH mine AS (
            SELECT e.id, e.title, e.kind, e.weekdays, e.start_minute, e.end_minute, n.place
            FROM unnest($2::uuid[]) WITH ORDINALITY AS n(id, place) JOIN schedule_events e ON e.id = n.id
            WHERE e.user_id = $1 AND e.on_date IS NULL),
        off AS (INSERT INTO schedule_skips (event_id, date) SELECT id, $3 FROM mine ON CONFLICT DO NOTHING RETURNING event_id)
        SELECT m.*, m.id IN (SELECT event_id FROM off) AS new FROM mine m ORDER BY m.place";
    let mut edit = Edit::default();
    for row in cx.db.rows(SQL, &[&cx.user.id, &events, &day]).await? {
        let event: Event = slovar_kit::db::Record::read(&row)?;
        if row.try_get("new")? {
            edit.undo.skips.push(Skipped { event_id: event.id, date: day });
        }
        edit.removed.push(event.shown(weekday_mask(day), Some(day)));
    }
    Ok(edit)
}

/// The calendar as it was before one change.
pub async fn undo(cx: &Cx, change: &Undo) -> Result<()> {
    const SKIPS: &str =
        "DELETE FROM schedule_skips s USING unnest($2::uuid[], $3::date[]) AS n(id, day), schedule_events e
        WHERE s.event_id = n.id AND s.date = n.day AND e.id = n.id AND e.user_id = $1";
    const PUT_BACK: &str = "INSERT INTO schedule_events AS e
            (id, user_id, title, kind, weekdays, start_minute, end_minute, on_date, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)
        ON CONFLICT (id) DO UPDATE SET title = excluded.title, kind = excluded.kind, weekdays = excluded.weekdays,
            start_minute = excluded.start_minute, end_minute = excluded.end_minute, on_date = excluded.on_date,
            updated_at = excluded.updated_at
        WHERE e.user_id = excluded.user_id";
    let (db, me, now) = (&cx.db, cx.user.id, At(cx.now));
    let (ids, days): (Vec<Uuid>, Vec<Date>) = change.skips.iter().map(|skip| (skip.event_id, skip.date)).unzip();
    db.begin();
    db.run("DELETE FROM schedule_events WHERE user_id = $1 AND id = ANY($2)", &[&me, &change.created]).await?;
    db.run(SKIPS, &[&me, &ids, &days]).await?;
    // Newest first, so a block changed twice in one go ends as it first was.
    for block in change.before.iter().rev() {
        let numbers = [block.weekdays.0, block.start_minute.0, block.end_minute.0].map(|number| number as i16);
        let params: [Param<'_>; 9] = [
            &block.id,
            &me,
            &&*block.title,
            &block.kind.code(),
            &numbers[0],
            &numbers[1],
            &numbers[2],
            &block.on_date,
            &now,
        ];
        db.run(PUT_BACK, &params).await?;
    }
    db.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(start: i16, end: i16, weekdays: i16) -> Block {
        Block { title: Text::cut("Sleep"), kind: Kind::Sleep, weekdays, start, end, on_date: None }
    }

    fn halves(block: Block) -> Vec<(i16, i16, i16)> {
        split_overnight(block).iter().map(|half| (half.start, half.end, half.weekdays)).collect()
    }

    #[test]
    fn a_block_past_midnight_is_two() {
        // Sunday night's morning is Monday's.
        assert_eq!(halves(block(1380, 420, 0b100_0001)), [(1380, 1440, 0b100_0001), (0, 420, 0b000_0011)]);
        assert_eq!(halves(block(1440, 420, 1)), [(0, 420, 0b10)]);
        assert_eq!(halves(block(1380, 0, 1)), [(1380, 1440, 1)]);
        assert_eq!(halves(block(60, 120, 1)), [(60, 120, 1)]);
    }
}
