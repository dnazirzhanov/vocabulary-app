//! Speaking: a question answered aloud, assessed in the background, and the archive of answers.

mod assess;
mod azure;
mod openai;
pub mod queue;
mod sessions;

use crate::bank::{self, SpeakingQuestion};
use crate::tasks::links::{Kind, linked};
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use slovar_kit::input::Query;
use slovar_kit::settings::listed;
use slovar_kit::{App, Cx, Error, Result, together};
use std::collections::HashSet;

/// The recording's own limit is a setting; past this the body isn't even read.
const MOST_BYTES: usize = 12 * 1024 * 1024;

pub fn routes() -> Router<App> {
    let recording = post(sessions::upload).layer(DefaultBodyLimit::max(MOST_BYTES)).get(sessions::audio);
    Router::new()
        .route("/api/speaking/questions", get(questions))
        .route("/api/speaking/sessions", get(sessions::list).post(sessions::create))
        .route("/api/speaking/sessions/{id}", get(sessions::show).delete(sessions::remove))
        .route("/api/speaking/sessions/{id}/retry", post(sessions::retry))
        .route("/api/speaking/sessions/{id}/audio", recording)
}

/// Which questions are open to a learner: all for a tester, and to look through for whoever sets a
/// group's tasks; else the ones a task of their group links (ADR 0096).
enum Open {
    Tester,
    Teacher(HashSet<String>),
    Linked(HashSet<String>),
}

impl Open {
    fn refused() -> Error {
        Error::new(403, "not_a_speaking_tester", "Speaking is not available for this account")
    }

    async fn to(cx: &Cx) -> Result<Self> {
        if listed(&cx.settings.speaking_testers, &cx.user.auth_subject) {
            return Ok(Self::Tester);
        }
        const TEACHES: &str = "SELECT EXISTS (SELECT 1 FROM group_members WHERE user_id = $1 AND role = 'owner')";
        let (teaches, linked) =
            together!(cx.db.value::<bool>(TEACHES, &[&cx.user.id]), linked(&cx.db, &cx.user, Kind::Speaking))?;
        match (teaches, linked) {
            (true, linked) => Ok(Self::Teacher(linked)),
            (false, linked) if linked.is_empty() => Err(Self::refused()),
            (false, linked) => Ok(Self::Linked(linked)),
        }
    }

    fn shows(&self, question: &str) -> bool {
        !matches!(self, Self::Linked(linked) if !linked.contains(question))
    }

    fn may_answer(&self, question: &str) -> Result<()> {
        match self {
            Self::Teacher(linked) | Self::Linked(linked) if !linked.contains(question) => Err(Self::refused()),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Exercise {
    Spontaneous,
    /// A sentence read out.
    Pronunciation,
}

impl Exercise {
    fn code(self) -> &'static str {
        match self {
            Self::Spontaneous => "spontaneous",
            Self::Pronunciation => "pronunciation",
        }
    }
}

#[derive(Deserialize)]
struct Asked {
    exercise_type: Option<String>,
}

async fn questions(cx: Cx, Query(asked): Query<Asked>) -> Result<Json<Vec<&'static SpeakingQuestion>>> {
    let open = Open::to(&cx).await?;
    let kind = asked.exercise_type.as_deref();
    if kind.is_some_and(|kind| !matches!(kind, "spontaneous" | "pronunciation")) {
        let message = "exercise_type must be spontaneous or pronunciation";
        return Err(Error::new(400, "invalid_exercise_type", message));
    }
    let wanted = |q: &&SpeakingQuestion| kind.is_none_or(|kind| q.exercise_type == kind) && open.shows(&q.id);
    Ok(Json(bank::SPEAKING.iter().filter(wanted).collect()))
}
