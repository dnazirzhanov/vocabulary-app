//! Who may do what in a group (ADR 0040): one table, so no route decides on its own. Everyone in a
//! group may see it, share its invite and leave; what only some may do is an action here. The
//! answer lists the caller's actions (`can`), so the web app never repeats this table.

use serde::Serialize;
use slovar_kit::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Rename,
    GiveDecks,
    ResetInvite,
    RemoveMember,
    TransferOwnership,
    DeleteGroup,
    ManageTests,
    /// The group's to-do list (ADR 0085): the teacher sets it; members tick their own.
    ManageTasks,
}

use Action::*;
const ALL: [Action; 8] =
    [Rename, GiveDecks, ResetInvite, RemoveMember, TransferOwnership, DeleteGroup, ManageTests, ManageTasks];

/// For now only the owner manages; an administrator joins later.
pub fn can(role: &str, _: Action) -> bool {
    role == "owner"
}

pub fn actions(role: &str) -> Vec<Action> {
    ALL.into_iter().filter(|action| can(role, *action)).collect()
}

/// 403 when the role may not: the caller can see the group, so it isn't a 404.
pub fn require(role: &str, action: Action, code: &'static str, message: &'static str) -> Result<()> {
    if can(role, action) { Ok(()) } else { Err(Error::new(403, code, message)) }
}

pub fn allowed(role: &str, action: Action) -> Result<()> {
    require(role, action, "not_allowed", "Your role in this group does not allow that")
}
