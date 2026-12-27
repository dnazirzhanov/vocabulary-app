//! Giving a deck to a group (ADR 0017): its members study it at their own pace, or by its «Выучить
//! к» (ADR 0028). Whoever gives it is a member too and learns it the same way.

use super::write::{lock_owner, mark};
use super::{DeckOut, Id, shown_one};
use crate::groups::group_not_found;
use crate::groups::rights::{Action, require};
use crate::study::shelf::{course_open, deck_not_found};
use axum::Json;
use axum::http::StatusCode;
use jiff::Timestamp;
use jiff::civil::Date;
use serde::Deserialize;
use slovar_core::days;
use slovar_kit::auth::User;
use slovar_kit::input::Path;
use slovar_kit::{At, Body, Cx, Db, Error, Result, Settings, record, together};
use uuid::Uuid;

record! {
    pub struct Givable { pub title: String, kind: String, words: i64 }
}

/// A deck I may give: one I wrote, or a level of the course (ADR 0065).
pub async fn givable(db: &Db, settings: &Settings, user: &User, deck_id: &str) -> Result<Givable> {
    const SQL: &str = "SELECT title, kind, (SELECT count(*) FROM deck_words WHERE deck_id = d.id) AS words FROM decks d
        WHERE d.id = $1 AND ((d.kind = 'user' AND d.owner_id = $2) OR (d.kind = 'course' AND d.status = 'published' AND $3))";
    db.first(SQL, &[&deck_id, &user.id, &course_open(settings, user)]).await?.ok_or_else(deck_not_found)
}

record! {
    struct Given { time_zone: String, role: String, given: Option<bool>, due_on: Option<Date> }
}

/// The group, for one who may give it decks, and how this deck stands in it. Not a member: 404,
/// as for any group; a member: 403, for they can see it.
async fn given(db: &Db, user: &User, group_id: Uuid, deck_id: &str) -> Result<Given> {
    const SQL: &str = "SELECT g.time_zone, m.role, a.removed_at IS NULL AND a.id IS NOT NULL AS given, a.due_on
        FROM groups g JOIN group_members m ON m.group_id = g.id AND m.user_id = $2
        LEFT JOIN deck_assignments a ON a.group_id = g.id AND a.deck_id = $3 WHERE g.id = $1";
    let found = db.first::<Given>(SQL, &[&group_id, &user.id, &deck_id]).await?.ok_or_else(group_not_found)?;
    require(&found.role, Action::GiveDecks, "not_group_owner", "Only the group's owner can give it words")?;
    Ok(found)
}

impl Given {
    fn today(&self, now: Timestamp) -> Date {
        days::local_date(now, &days::zone(&self.time_zone).unwrap_or(jiff::tz::TimeZone::UTC))
    }

    /// A deadline is a day still to come on the group's clock, today at the earliest.
    fn check(&self, due_on: Option<Date>, now: Timestamp) -> Result<()> {
        if due_on.is_some_and(|due_on| due_on < self.today(now)) {
            return Err(Error::invalid("due_in_past", "Pick today or a later day"));
        }
        Ok(())
    }
}

/// Publishes the deck and gives it to a group I own; the caller has begun and commits. Repeating
/// it only sets the deadline. One taken back is given again, and keeps its deadline if the date is
/// still to come (ADR 0049). Returns the deck's title.
pub async fn give(
    db: &Db,
    settings: &Settings,
    user: &User,
    deck_id: &str,
    group_id: Uuid,
    due_on: Option<Date>,
    now: Timestamp,
) -> Result<String> {
    const SQL: &str = "
        WITH published AS (UPDATE decks SET status = 'published' WHERE id = $2 AND kind = 'user')
        INSERT INTO deck_assignments (id, group_id, deck_id, assigned_by, assigned_at, due_on)
        VALUES ($6, $1, $2, $3, $4, $5)
        ON CONFLICT (group_id, deck_id) DO UPDATE SET removed_at = NULL, due_on = excluded.due_on";
    lock_owner(db, user.id).await?;
    let (deck, group) = together!(givable(db, settings, user, deck_id), given(db, user, group_id, deck_id))?;
    if deck.words == 0 {
        return Err(Error::conflict("deck_empty", "Add a word first"));
    }
    group.check(due_on, now)?;
    let before = group.due_on.filter(|due_on| group.given == Some(false) && *due_on >= group.today(now));
    let due_on = due_on.or(before);
    db.run(SQL, &[&group_id, &deck_id, &user.id, &At(now), &due_on, &Uuid::new_v4()]).await?;
    if deck.kind == "user" {
        mark(db, deck_id, At(now)).await?;
    }
    Ok(deck.title)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishIn {
    group_id: Uuid,
    due_on: Option<Date>,
}

pub async fn publish(cx: Cx, Path(deck_id): Path<Id>, Body(body): Body<PublishIn>) -> Result<Json<DeckOut>> {
    cx.db.begin();
    give(&cx.db, &cx.settings, &cx.user, &deck_id, body.group_id, body.due_on, cx.now).await?;
    let (_, deck) = together!(cx.db.commit(), shown_one(&cx.db, &deck_id, Some(cx.user.id)))?;
    Ok(Json(deck))
}

fn not_given() -> Error {
    Error::missing("assignment_not_found", "This deck is not given to the group")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DueIn {
    #[serde(deserialize_with = "Option::deserialize")]
    due_on: Option<Date>,
}

/// Changes or removes a given deck's deadline.
pub async fn set_due(
    cx: Cx,
    Path((group_id, deck_id)): Path<(Uuid, Id)>,
    Body(body): Body<DueIn>,
) -> Result<Json<DeckOut>> {
    let group = given(&cx.db, &cx.user, group_id, &deck_id).await?;
    if group.given != Some(true) {
        return Err(not_given());
    }
    group.check(body.due_on, cx.now)?;
    const SQL: &str = "UPDATE deck_assignments SET due_on = $3 WHERE group_id = $1 AND deck_id = $2";
    cx.db.run(SQL, &[&group_id, &&*deck_id, &body.due_on]).await?;
    Ok(Json(shown_one(&cx.db, &deck_id, Some(cx.user.id)).await?))
}

/// Its words are no longer introduced to the group; what was learned stays.
pub async fn take_back(cx: Cx, Path((group_id, deck_id)): Path<(Uuid, Id)>) -> Result<StatusCode> {
    if given(&cx.db, &cx.user, group_id, &deck_id).await?.given != Some(true) {
        return Err(not_given());
    }
    const SQL: &str = "UPDATE deck_assignments SET removed_at = $3 WHERE group_id = $1 AND deck_id = $2";
    cx.db.run(SQL, &[&group_id, &&*deck_id, &At(cx.now)]).await?;
    Ok(StatusCode::NO_CONTENT)
}
