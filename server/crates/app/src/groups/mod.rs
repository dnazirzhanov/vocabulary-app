//! Groups: friends or a class studying alongside (ADR 0011). Learners may be minors, so a group
//! shows each member's name only (ADR 0057), has no chat, and is joined by an invite code.

mod attempt;
pub mod board;
pub mod rights;
pub mod tests;

use crate::me::remember_zone;
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use rand::seq::IndexedRandom;
use rights::{Action, allowed, require};
use serde::{Deserialize, Serialize};
use slovar_core::names::{is_rude, link_like, squash};
use slovar_kit::auth::User;
use slovar_kit::db::Param;
use slovar_kit::input::{Path, Query, Text};
use slovar_kit::limits::{Limit, MINUTE};
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, record, together};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/groups", get(board::mine).post(create))
        .route("/api/groups/join/{code}", get(preview).post(join))
        .route("/api/groups/{group_id}", patch(rename).delete(remove))
        .route("/api/groups/{group_id}/board", get(board::show))
        .route("/api/groups/{group_id}/invite", post(reset_invite))
        .route("/api/groups/{group_id}/owner", put(hand_over))
        .route("/api/groups/{group_id}/members/me", delete(leave))
        .route("/api/groups/{group_id}/members/{member_id}", delete(remove_member))
        .merge(tests::routes())
}

const MOST_GROUPS: i64 = 5;
const MOST_MEMBERS: i64 = 50;
const JOINS: Limit = Limit {
    name: "joins",
    window: MINUTE,
    code: "rate_limited",
    message: "Too many invite codes tried; wait a minute",
};
const JOINS_A_MINUTE: usize = 10;

pub fn group_not_found() -> Error {
    Error::missing("group_not_found", "Group not found")
}

record! {
    /// A group, and me in it.
    pub struct Mine {
        pub id: Uuid,
        pub name: String,
        pub invite_code: String,
        pub time_zone: String,
        /// Me, as the group knows me: a member, never a user's id.
        pub member_id: Uuid,
        pub role: String,
        pub members: i64,
    }
}

/// [`Mine`]'s columns, of `groups g` and my `group_members me`.
macro_rules! mine_columns {
    () => {
        "g.id, g.name, g.invite_code, g.time_zone, me.id AS member_id, me.role,
            (SELECT count(*) FROM group_members c WHERE c.group_id = g.id) AS members"
    };
}
pub(crate) use mine_columns;

/// A group I am in. Someone else's is indistinguishable from a missing one.
pub async fn membership(db: &Db, user: &User, group_id: Uuid) -> Result<Mine> {
    const SQL: &str = concat!(
        "SELECT ",
        mine_columns!(),
        " FROM groups g JOIN group_members me ON me.group_id = g.id WHERE g.id = $1 AND me.user_id = $2"
    );
    db.first(SQL, &[&group_id, &user.id]).await?.ok_or_else(group_not_found)
}

#[derive(Serialize)]
pub struct GroupOut {
    id: Uuid,
    pub name: String,
    invite_code: String,
    member_count: i64,
    role: String,
    can: Vec<Action>,
}

impl From<Mine> for GroupOut {
    fn from(group: Mine) -> Self {
        Self {
            id: group.id,
            name: group.name,
            invite_code: group.invite_code,
            member_count: group.members,
            can: rights::actions(&group.role),
            role: group.role,
        }
    }
}

type Name = Text<2, 40>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: Name,
}

fn group_name(raw: &str) -> Result<String> {
    let name = squash(raw);
    if !(2..=40).contains(&name.chars().count()) || name.contains(['@', '<']) || link_like(&name) {
        return Err(Error::invalid("invalid_group_name", "Use 2–40 characters, without links"));
    }
    if is_rude(&name) { Err(Error::invalid("name_not_allowed", "Choose another name")) } else { Ok(name) }
}

/// Everyone in a group is shown by name, so one is needed first.
fn require_name(user: &User) -> Result<()> {
    let unnamed = || Error::conflict("name_required", "Say your name before joining a group");
    user.name.as_ref().map(drop).ok_or_else(unnamed)
}

fn new_code() -> String {
    // No 0/O or 1/I to misread.
    const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..8).filter_map(|_| LETTERS.choose(&mut rng)).map(|letter| char::from(*letter)).collect()
}

/// Runs a change of the group ($1) that needs an unused invite code ($2); one of 32^8 is very
/// rarely taken. The caller commits.
async fn with_new_code(db: &Db, sql: &str, group_id: Uuid, others: &[Param<'_>]) -> Result<()> {
    db.begin();
    for _ in 0..5 {
        db.savepoint().await?;
        let code = new_code();
        let params: Vec<Param<'_>> =
            [&group_id as Param<'_>, &code].into_iter().chain(others.iter().copied()).collect();
        match db.run(sql, &params).await {
            Err(error) if error.is_duplicate() => db.back_to_savepoint().await?,
            other => return other.map(drop),
        }
    }
    Err(Error::new(503, "code_unavailable", "Could not create an invite code; try again"))
}

async fn my_group_count(db: &Db, user: &User) -> Result<i64> {
    db.value("SELECT count(*) FROM group_members WHERE user_id = $1", &[&user.id]).await
}

fn too_many() -> Error {
    Error::conflict("too_many_groups", format!("At most {MOST_GROUPS} groups per learner"))
}

const ADD_MEMBER: &str =
    "INSERT INTO group_members (id, group_id, user_id, role, joined_at) VALUES ($1, $2, $3, $4, $5)";

async fn create(mut cx: Cx, Body(body): Body<Named>) -> Result<(StatusCode, Json<GroupOut>)> {
    remember_zone(&mut cx).await?;
    require_name(&cx.user)?;
    if my_group_count(&cx.db, &cx.user).await? >= MOST_GROUPS {
        return Err(too_many());
    }
    let (name, id) = (group_name(&body.name)?, Uuid::new_v4());
    let zone = cx.zone.iana_name().unwrap_or("UTC");
    const SQL: &str = "INSERT INTO groups (id, invite_code, name, time_zone) VALUES ($1, $2, $3, $4)";
    with_new_code(&cx.db, SQL, id, &[&name, &zone]).await?;
    cx.db.run(ADD_MEMBER, &[&Uuid::new_v4(), &id, &cx.user.id, &"owner", &At(cx.now)]).await?;
    cx.db.commit().await?;
    Ok((StatusCode::CREATED, Json(membership(&cx.db, &cx.user, id).await?.into())))
}

record! {
    struct Invited { id: Uuid, name: String, members: i64, member: bool }
}

/// The group an invite is to. A code is typed with spaces, hyphens and small letters.
async fn invited(cx: &Cx, code: &str) -> Result<Invited> {
    const SQL: &str = "SELECT g.id, g.name, (SELECT count(*) FROM group_members c WHERE c.group_id = g.id) AS members,
            EXISTS (SELECT 1 FROM group_members m WHERE m.group_id = g.id AND m.user_id = $2) AS member
        FROM groups g WHERE g.invite_code = $1";
    let code: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    let missing = || Error::missing("invite_not_found", "This invite code does not exist");
    cx.db.first(SQL, &[&code.to_uppercase(), &cx.user.id]).await?.ok_or_else(missing)
}

type Code = Text<4, 16>;

/// What an invite shows before joining: no member names.
#[derive(Serialize)]
struct Preview {
    name: String,
    member_count: i64,
    already_member: bool,
}

async fn preview(cx: Cx, Path(code): Path<Code>) -> Result<Json<Preview>> {
    cx.count(&JOINS, JOINS_A_MINUTE)?;
    let group = invited(&cx, &code).await?;
    Ok(Json(Preview { name: group.name, member_count: group.members, already_member: group.member }))
}

async fn join(mut cx: Cx, Path(code): Path<Code>) -> Result<Json<GroupOut>> {
    cx.count(&JOINS, JOINS_A_MINUTE)?;
    remember_zone(&mut cx).await?;
    require_name(&cx.user)?;
    let (group, mine) = together!(invited(&cx, &code), my_group_count(&cx.db, &cx.user))?;
    // A second tap on the link: already in.
    if !group.member {
        if mine >= MOST_GROUPS {
            return Err(too_many());
        }
        if group.members >= MOST_MEMBERS {
            return Err(Error::conflict("group_full", format!("A group holds at most {MOST_MEMBERS} learners")));
        }
        let joined = cx.db.run(ADD_MEMBER, &[&Uuid::new_v4(), &group.id, &cx.user.id, &"member", &At(cx.now)]).await;
        joined.map(drop).or_else(|error| if error.is_duplicate() { Ok(()) } else { Err(error) })?;
    }
    Ok(Json(membership(&cx.db, &cx.user, group.id).await?.into()))
}

/// Takes a member out. The longest-standing one takes over from an owner; an empty group goes.
async fn take_out(db: &Db, group_id: Uuid, member_id: Uuid) -> Result<()> {
    db.run("DELETE FROM group_members WHERE id = $1", &[&member_id]).await?;
    const HEIR: &str = "UPDATE group_members SET role = 'owner'
        WHERE id = (SELECT id FROM group_members WHERE group_id = $1 ORDER BY joined_at LIMIT 1)
            AND NOT EXISTS (SELECT 1 FROM group_members WHERE group_id = $1 AND role = 'owner')";
    db.run(HEIR, &[&group_id]).await?;
    const EMPTY: &str =
        "DELETE FROM groups WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM group_members WHERE group_id = $1)";
    db.run(EMPTY, &[&group_id]).await?;
    Ok(())
}

/// Before an account is deleted; the caller commits.
pub async fn leave_all(db: &Db, user_id: Uuid) -> Result<()> {
    for row in db.rows("SELECT group_id, id FROM group_members WHERE user_id = $1", &[&user_id]).await? {
        take_out(db, row.try_get(0)?, row.try_get(1)?).await?;
    }
    Ok(())
}

async fn is_member(db: &Db, group_id: Uuid, member_id: Uuid) -> Result<()> {
    const SQL: &str = "SELECT 1 FROM group_members WHERE id = $1 AND group_id = $2";
    let missing = || Error::missing("member_not_found", "Member not found");
    db.opt(SQL, &[&member_id, &group_id]).await?.map(drop).ok_or_else(missing)
}

const HAND_OVER: &str = "UPDATE group_members SET role = CASE WHEN id = $2 THEN 'owner' ELSE 'member' END
    WHERE group_id = $1 AND id IN ($2, $3)";
const ONLY_OWNER: &str = "Only the owner hands a group over";

#[derive(Deserialize)]
struct Leaving {
    /// Who takes the group over.
    successor: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    member_id: Uuid,
}

/// Anyone may leave. An owner names who takes over; without a name the longest-standing member
/// does.
async fn leave(cx: Cx, Path(group_id): Path<Uuid>, Query(leaving): Query<Leaving>) -> Result<StatusCode> {
    let me = membership(&cx.db, &cx.user, group_id).await?;
    cx.db.begin();
    if let Some(heir) = leaving.successor {
        require(&me.role, Action::TransferOwnership, "not_owner", ONLY_OWNER)?;
        is_member(&cx.db, group_id, heir).await?;
        if heir == me.member_id {
            return Err(Error::conflict("already_owner", "Name someone else to take the group over"));
        }
        cx.db.run(HAND_OVER, &[&group_id, &heir, &me.member_id]).await?;
    }
    take_out(&cx.db, group_id, me.member_id).await?;
    cx.db.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_member(cx: Cx, Path((group_id, member_id)): Path<(Uuid, Uuid)>) -> Result<StatusCode> {
    let me = membership(&cx.db, &cx.user, group_id).await?;
    require(&me.role, Action::RemoveMember, "not_owner", "Only the group's owner can remove members")?;
    is_member(&cx.db, group_id, member_id).await?;
    if member_id == me.member_id {
        return Err(Error::conflict("cannot_remove_self", "Leave the group instead"));
    }
    cx.db.begin();
    take_out(&cx.db, group_id, member_id).await?;
    cx.db.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn rename(cx: Cx, Path(group_id): Path<Uuid>, Body(body): Body<Named>) -> Result<Json<GroupOut>> {
    let mut me = membership(&cx.db, &cx.user, group_id).await?;
    allowed(&me.role, Action::Rename)?;
    me.name = group_name(&body.name)?;
    cx.db.run("UPDATE groups SET name = $2 WHERE id = $1", &[&group_id, &me.name]).await?;
    Ok(Json(me.into()))
}

/// A new invite code; the old link stops working.
async fn reset_invite(cx: Cx, Path(group_id): Path<Uuid>) -> Result<Json<GroupOut>> {
    let me = membership(&cx.db, &cx.user, group_id).await?;
    allowed(&me.role, Action::ResetInvite)?;
    const SQL: &str = "UPDATE groups SET invite_code = $2 WHERE id = $1";
    with_new_code(&cx.db, SQL, group_id, &[]).await?;
    cx.db.commit().await?;
    Ok(Json(membership(&cx.db, &cx.user, group_id).await?.into()))
}

/// The owner hands the group to a member and becomes an ordinary member.
async fn hand_over(cx: Cx, Path(group_id): Path<Uuid>, Body(to): Body<Member>) -> Result<Json<GroupOut>> {
    let mut me = membership(&cx.db, &cx.user, group_id).await?;
    require(&me.role, Action::TransferOwnership, "not_owner", ONLY_OWNER)?;
    is_member(&cx.db, group_id, to.member_id).await?;
    if to.member_id == me.member_id {
        return Err(Error::conflict("already_owner", "You already own this group"));
    }
    cx.db.run(HAND_OVER, &[&group_id, &to.member_id, &me.member_id]).await?;
    me.role = "member".into();
    Ok(Json(me.into()))
}

/// The group, its memberships and its assignments go; decks and what everyone learned stay.
async fn remove(cx: Cx, Path(group_id): Path<Uuid>) -> Result<StatusCode> {
    let me = membership(&cx.db, &cx.user, group_id).await?;
    allowed(&me.role, Action::DeleteGroup)?;
    cx.db.run("DELETE FROM groups WHERE id = $1", &[&group_id]).await?;
    Ok(StatusCode::NO_CONTENT)
}
