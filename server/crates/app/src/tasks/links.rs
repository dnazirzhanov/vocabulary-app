//! A group task's material (ADR 0096): a deck, a reading, an essay or speaking question, or a
//! shadowing exercise. Members open it from the task, and doing it ticks the task that day. A
//! linked deck or reading is also given to the group; the rest open for the members of a group
//! that links them, even where the section isn't open to them yet.

use super::Task;
use crate::{bank, decks, reading, shadowing};
use jiff::Timestamp;
use jiff::civil::Date;
use serde::Deserialize;
use slovar_kit::auth::User;
use slovar_kit::input::Text;
use slovar_kit::{At, Cx, Db, Error, Result};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Deck,
    Reading,
    Writing,
    Speaking,
    Shadowing,
}

impl Kind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Deck => "deck",
            Self::Reading => "reading",
            Self::Writing => "writing",
            Self::Speaking => "speaking",
            Self::Shadowing => "shadowing",
        }
    }
}

#[derive(Deserialize)]
pub struct LinkIn {
    kind: Kind,
    #[serde(rename = "ref")]
    reference: Text<1, 80>,
}

impl LinkIn {
    pub fn into_parts(self) -> (String, String) {
        (self.kind.code().into(), self.reference.into_inner())
    }
}

/// Checks the material and makes it the group's; returns its title. The caller commits.
pub async fn attach(cx: &Cx, group_id: Option<Uuid>, link: &LinkIn) -> Result<String> {
    let needs_group = || Error::invalid("link_needs_group", "Only a group's task links material");
    let group_id = group_id.ok_or_else(needs_group)?;
    let no_question = || Error::missing("question_not_found", "No such question");
    let reference = &*link.reference;
    match link.kind {
        Kind::Deck => {
            // As «Дать группе» does: the teacher's own deck, or a course level.
            decks::give::give(&cx.db, &cx.settings, &cx.user, reference, group_id, None, cx.now).await
        }
        Kind::Reading => reading::give::for_task(cx, group_id, reference).await,
        Kind::Writing => bank::writing(reference).map(|question| question.title.clone()).ok_or_else(no_question),
        Kind::Speaking => bank::speaking(reference).map(|question| question.text.clone()).ok_or_else(no_question),
        // Someone's own YouTube exercise is theirs to give (ADR 0097): never another learner's.
        Kind::Shadowing => match Uuid::parse_str(reference) {
            Ok(id) => shadowing::open(&cx.db, &cx.user, id).await.map(|exercise| exercise.title),
            Err(_) => Err(shadowing::not_found()),
        },
    }
}

/// What my groups' tasks link, of one kind: these open for me.
pub async fn linked(db: &Db, user: &User, kind: Kind) -> Result<HashSet<String>> {
    const SQL: &str = "SELECT DISTINCT t.link_ref FROM tasks t JOIN group_members m ON m.group_id = t.group_id
        WHERE m.user_id = $1 AND t.deleted_at IS NULL AND t.link_kind = $2 AND t.link_ref IS NOT NULL";
    Ok(db.column::<String>(SQL, &[&user.id, &kind.code()]).await?.into_iter().collect())
}

/// For each task with material and each learner, the days, on the learner's own clock, they did
/// it: a lesson finished on the deck, the reading's questions answered, the essay sent, the answer
/// recorded.
pub async fn done_days(
    db: &Db,
    tasks: &[Task],
    learners: &[Uuid],
    since: Timestamp,
) -> Result<HashMap<(Uuid, Uuid), HashSet<Date>>> {
    // Each branch is planned away for tasks of the other kinds.
    const SQL: &str = "SELECT DISTINCT t.id, d.user_id, (d.at AT TIME ZONE coalesce(u.time_zone, 'UTC'))::date
        FROM tasks t CROSS JOIN LATERAL (
            SELECT s.user_id, s.completed_at AS at FROM learning_sessions s
            WHERE t.link_kind = 'deck' AND s.deck_id = t.link_ref AND s.user_id = ANY($2) AND s.completed_at >= $3
            UNION ALL
            SELECT a.user_id, a.sent_at FROM reading_answers a
            WHERE t.link_kind = 'reading' AND a.reading_ref = t.link_ref AND a.user_id = ANY($2) AND a.sent_at >= $3
            UNION ALL
            SELECT w.user_id, w.created_at FROM writing_submissions w
            WHERE t.link_kind = 'writing' AND w.question_id = t.link_ref AND w.user_id = ANY($2) AND w.created_at >= $3
            UNION ALL
            SELECT s.user_id, s.completed_at FROM speaking_sessions s
            WHERE t.link_kind = 'speaking' AND s.question_id = t.link_ref AND s.user_id = ANY($2)
                AND s.status = 'done' AND s.completed_at >= $3
            UNION ALL
            SELECT a.user_id, a.completed_at FROM shadowing_attempts a
            WHERE t.link_kind = 'shadowing' AND a.exercise_id::text = t.link_ref AND a.user_id = ANY($2)
                AND a.completed_at >= $3
        ) d JOIN users u ON u.id = d.user_id WHERE t.id = ANY($1)";
    let ids: Vec<Uuid> = tasks.iter().filter(|task| task.link_kind.is_some()).map(|task| task.id).collect();
    let mut found: HashMap<(Uuid, Uuid), HashSet<Date>> = HashMap::new();
    if ids.is_empty() {
        return Ok(found);
    }
    for row in db.rows(SQL, &[&ids, &learners, &At(since)]).await? {
        found.entry((row.try_get(0)?, row.try_get(1)?)).or_default().insert(row.try_get(2)?);
    }
    Ok(found)
}
