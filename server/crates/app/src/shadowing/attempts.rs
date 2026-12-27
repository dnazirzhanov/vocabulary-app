//! A learner's own recordings of an exercise.

use super::{not_found, open};
use crate::recording::{Recording, extension};
use axum::Json;
use axum::extract::Multipart;
use axum::http::HeaderMap;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use slovar_kit::input::Path;
use slovar_kit::{At, Body, Cx, Error, Result, record, together};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct New {
    exercise_id: Uuid,
}

record! {
    #[derive(Serialize)]
    pub struct Attempt {
        id: Uuid,
        exercise_id: Uuid,
        duration_ms: Option<i32>,
        completed_at: Option<At>,
        created_at: At,
    }
}

macro_rules! attempt {
    () => {
        "id, exercise_id, duration_ms, completed_at, created_at"
    };
}

fn missing() -> Error {
    Error::missing("attempt_not_found", "Attempt not found")
}

pub async fn create(cx: Cx, Body(new): Body<New>) -> Result<Json<Attempt>> {
    const SQL: &str =
        concat!("INSERT INTO shadowing_attempts (id, user_id, exercise_id) VALUES ($1, $2, $3) RETURNING ", attempt!());
    let exercise = open(&cx.db, &cx.user, new.exercise_id).await?;
    let made = cx.db.first(SQL, &[&Uuid::new_v4(), &cx.user.id, &exercise.id]).await?;
    made.map(Json).ok_or_else(missing)
}

pub async fn upload(mut cx: Cx, Path(id): Path<Uuid>, form: Multipart) -> Result<Json<Attempt>> {
    const MINE: &str = "SELECT 1 FROM shadowing_attempts WHERE id = $1 AND user_id = $2";
    const KEEP: &str = concat!(
        "UPDATE shadowing_attempts SET audio_path = $3, audio_mime_type = $4, duration_ms = $5
        WHERE id = $1 AND user_id = $2 RETURNING ",
        attempt!()
    );
    cx.db.opt(MINE, &[&id, &cx.user.id]).await?.ok_or_else(missing)?;
    let (storage, most, me) = (cx.app.storage()?, cx.settings.speaking_max_audio_bytes, cx.user.id);
    let kept = async {
        let recording = Recording::read(form, most).await?;
        let path = format!("shadowing/{me}/{id}{}", extension(&recording.kind));
        storage.put(&path, recording.content, &recording.kind).await?;
        Ok((path, recording.kind, recording.duration_ms))
    };
    let (path, kind, duration_ms) = cx.outside(kept).await?;
    let kept = cx.db.first(KEEP, &[&id, &me, &path, &kind, &duration_ms]).await?;
    kept.map(Json).ok_or_else(missing)
}

pub async fn audio(cx: Cx, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Response> {
    const SQL: &str = "SELECT audio_path, audio_mime_type FROM shadowing_attempts WHERE id = $1 AND user_id = $2";
    let row = cx.db.opt(SQL, &[&id, &cx.user.id]).await?.ok_or_else(missing)?;
    let not_yet = || Error::missing("audio_not_available", "Audio not uploaded yet");
    let path: String = row.try_get::<_, Option<String>>(0)?.ok_or_else(not_yet)?;
    let kind: Option<String> = row.try_get(1)?;
    let storage = cx.app.storage()?;
    drop(cx);
    storage.answer(&path, kind.as_deref().unwrap_or("audio/webm"), "private", &headers).await
}

pub async fn complete(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Attempt>> {
    const SQL: &str = concat!(
        "UPDATE shadowing_attempts SET completed_at = now() WHERE id = $1 AND user_id = $2 RETURNING ",
        attempt!()
    );
    cx.db.first(SQL, &[&id, &cx.user.id]).await?.map(Json).ok_or_else(missing)
}

const ACTIVE: &str = "SELECT 1 FROM shadowing_exercises WHERE id = $1 AND is_active";

#[derive(Serialize)]
pub struct Status {
    exercise_id: Uuid,
    attempts_count: i64,
    completed_count: i64,
    last_attempted_at: Option<At>,
}

pub async fn status(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Status>> {
    const SQL: &str = "SELECT count(*), count(completed_at), max(created_at) FROM shadowing_attempts
        WHERE user_id = $1 AND exercise_id = $2";
    let (active, row) = together!(cx.db.opt(ACTIVE, &[&id]), cx.db.one(SQL, &[&cx.user.id, &id]))?;
    active.ok_or_else(not_found)?;
    Ok(Json(Status {
        exercise_id: id,
        attempts_count: row.try_get(0)?,
        completed_count: row.try_get(1)?,
        last_attempted_at: row.try_get(2)?,
    }))
}

record! {
    #[derive(Serialize)]
    pub struct Mine {
        id: Uuid,
        duration_ms: Option<i32>,
        completed_at: Option<At>,
        created_at: At,
        has_audio: bool,
    }
}

pub async fn mine(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Vec<Mine>>> {
    const SQL: &str = "SELECT id, duration_ms, completed_at, created_at, coalesce(audio_path, '') <> '' AS has_audio
        FROM shadowing_attempts WHERE user_id = $1 AND exercise_id = $2 ORDER BY created_at DESC";
    let (active, mine) = together!(cx.db.opt(ACTIVE, &[&id]), cx.db.all(SQL, &[&cx.user.id, &id]))?;
    active.ok_or_else(not_found)?;
    Ok(Json(mine))
}
