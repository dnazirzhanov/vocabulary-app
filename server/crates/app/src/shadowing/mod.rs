//! Shadowing: repeating after a recording, a sentence at a time. The app's own exercises play a
//! file; a learner's own play a YouTube video in YouTube's player (ADR 0097): only its id, the
//! chosen part and the sentences with their times are kept.

mod attempts;
mod captions;
mod youtube;

use crate::tasks::links::{Kind, linked};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use slovar_kit::auth::User;
use slovar_kit::input::Path;
use slovar_kit::{App, Cx, Db, Error, Result, record, together};
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

/// Bodies carrying a recording; the setting is checked as it is read.
const MOST_BYTES: usize = 12 * 1024 * 1024;

pub fn routes() -> Router<App> {
    let recording = post(attempts::upload).layer(DefaultBodyLimit::max(MOST_BYTES)).get(attempts::audio);
    Router::new()
        .route("/api/shadowing/exercises", get(list).post(youtube::create))
        .route("/api/shadowing/exercises/{id}", axum::routing::patch(youtube::update).delete(youtube::remove))
        .route("/api/shadowing/exercises/{id}/audio", get(audio))
        .route("/api/shadowing/exercises/{id}/attempts", get(attempts::status))
        .route("/api/shadowing/exercises/{id}/my-attempts", get(attempts::mine))
        .route("/api/shadowing/youtube/check", post(youtube::check))
        .route("/api/shadowing/youtube/transcript", post(captions::transcript))
        .route("/api/shadowing/attempts", post(attempts::create))
        .route("/api/shadowing/attempts/{id}/audio", recording)
        .route("/api/shadowing/attempts/{id}/complete", post(attempts::complete))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Sentence {
    #[serde(default)]
    pub start_ms: i64,
    #[serde(default)]
    pub end_ms: i64,
    #[serde(default)]
    pub text: String,
}

record! {
    #[derive(Serialize)]
    pub struct Exercise {
        pub id: Uuid,
        slug: String,
        pub title: String,
        description: String,
        difficulty: String,
        language: String,
        duration_ms: i32,
        transcript: String,
        sentences: Jsonb<Vec<Sentence>>,
        speaker: Option<String>,
        has_audio: bool,
        display_order: i32,
        /// `file`, or `youtube`: then its sentences' times are the video's.
        source: String,
        youtube_id: Option<String>,
        clip_start_ms: Option<i32>,
        clip_end_ms: Option<i32>,
        thumbnail_url: Option<String>,
        /// Made by this learner.
        mine: bool,
        /// One of the app's own.
        #[serde(skip)]
        curated: bool,
    }
}

/// [`Exercise`]'s columns, `$1` being who asks.
macro_rules! exercise {
    () => {
        "id, slug, title, description, difficulty, language, duration_ms, transcript, sentences, speaker,
        coalesce(audio_path, '') <> '' AS has_audio, display_order, source, youtube_id, clip_start_ms, clip_end_ms,
        thumbnail_url, (created_by = $1) IS TRUE AS mine, created_by IS NULL AS curated"
    };
}
use exercise;

impl Exercise {
    pub fn sentence(&self, place: usize) -> Option<String> {
        self.sentences.0.get(place).map(|sentence| sentence.text.clone()).filter(|text| !text.is_empty())
    }
}

pub fn not_found() -> Error {
    Error::missing("exercise_not_found", "Exercise not found")
}

/// An exercise this learner may open: the app's own, one they made, or one linked by a task of
/// their group's.
pub async fn open(db: &Db, user: &User, id: Uuid) -> Result<Exercise> {
    const SQL: &str = concat!("SELECT ", exercise!(), " FROM shadowing_exercises WHERE id = $2 AND is_active");
    let (exercise, linked) = together!(db.first::<Exercise>(SQL, &[&user.id, &id]), linked(db, user, Kind::Shadowing))?;
    let may = |exercise: &Exercise| exercise.curated || exercise.mine || linked.contains(&id.to_string());
    exercise.filter(may).ok_or_else(not_found)
}

/// Curated ones, my own, and those my groups' tasks link: my own first.
async fn list(cx: Cx) -> Result<Json<Vec<Exercise>>> {
    const SQL: &str = concat!(
        "SELECT ",
        exercise!(),
        " FROM shadowing_exercises e WHERE is_active AND (created_by IS NULL OR created_by = $1 OR id::text IN (
            SELECT t.link_ref FROM tasks t JOIN group_members m ON m.group_id = t.group_id
            WHERE m.user_id = $1 AND t.deleted_at IS NULL AND t.link_kind = 'shadowing'))
        ORDER BY created_by IS NULL, display_order, created_at DESC"
    );
    Ok(Json(cx.db.all(SQL, &[&cx.user.id]).await?))
}

/// A curated exercise's recording. The player's own request can't say who asks.
async fn audio(State(app): State<App>, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Response> {
    const SQL: &str = "SELECT audio_path, audio_mime_type FROM shadowing_exercises WHERE id = $1 AND is_active";
    let row = app.db().await?.opt(SQL, &[&id]).await?.ok_or_else(not_found)?;
    let path = row.try_get::<_, Option<String>>(0)?.filter(|path| !path.is_empty());
    let path = path.ok_or_else(|| Error::missing("audio_not_available", "Audio not available for this exercise"))?;
    let kind = row.try_get::<_, Option<String>>(1)?.filter(|kind| !kind.is_empty());
    let storage = app.storage()?;
    if let Some(address) = storage.address(&path).await? {
        return Ok((StatusCode::FOUND, [(header::LOCATION, address)]).into_response());
    }
    storage.answer(&path, kind.as_deref().unwrap_or("audio/mpeg"), "public, max-age=3600", &headers).await
}
