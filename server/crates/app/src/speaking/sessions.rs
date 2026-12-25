//! One answer: started, recorded, read with its assessment, assessed again, deleted.

use super::queue::{self, ours};
use super::{Exercise, Open};
use crate::bank;
use crate::recording::{Recording, extension};
use axum::Json;
use axum::extract::Multipart;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use slovar_kit::db::Row;
use slovar_kit::input::{Path, Query, Text};
use slovar_kit::limits::{DAY, Limit};
use slovar_kit::{At, Body, Cx, Error, Result, record, together};
use uuid::Uuid;

/// Each is one recording kept and one paid assessment.
const SESSIONS: Limit = Limit {
    name: "speaking-sessions",
    window: DAY,
    code: "speaking_session_limit",
    message: "Too many speaking sessions today; try again tomorrow",
};
/// The recorder stops at 3:00; the margin covers a late stop.
const LONGEST_MS: i32 = 190_000;
/// Why a session failed when the learner deleted it.
const DELETED: &str = "deleted_by_user";

fn missing() -> Error {
    Error::missing("session_not_found", "No such speaking session.")
}

#[derive(Deserialize)]
pub struct New {
    exercise_type: Exercise,
    question_id: Text<1, 64>,
}

record! {
    #[derive(Serialize)]
    pub struct Session {
        id: Uuid,
        exercise_type: String,
        question_id: String,
        status: String,
        failure_reason: Option<String>,
        started_at: At,
        completed_at: Option<At>,
    }
}

macro_rules! session {
    () => {
        "s.id, s.exercise_type, s.question_id, s.status, s.failure_reason, s.started_at, s.completed_at"
    };
}

pub async fn create(cx: Cx, Body(new): Body<New>) -> Result<Json<Session>> {
    const SQL: &str = concat!(
        "INSERT INTO speaking_sessions AS s (id, user_id, exercise_type, question_id, status)
        VALUES ($1, $2, $3, $4, 'created') RETURNING ",
        session!()
    );
    let open = Open::to(&cx).await?;
    cx.count(&SESSIONS, cx.settings.speaking_sessions_per_day)?;
    open.may_answer(&new.question_id)?;
    let unknown = || Error::missing("question_not_found", "Unknown question");
    let question = bank::speaking(&new.question_id).ok_or_else(unknown)?;
    let kind = new.exercise_type.code();
    if question.exercise_type != kind {
        return Err(Error::new(400, "question_type_mismatch", "Question does not match exercise_type."));
    }
    let made = cx.db.first(SQL, &[&Uuid::new_v4(), &cx.user.id, &kind, &question.id]).await?;
    made.map(Json).ok_or_else(missing)
}

#[derive(Deserialize)]
pub struct Which {
    question_id: Option<String>,
}

record! {
    #[derive(Serialize)]
    pub struct Summary {
        id: Uuid,
        question_id: String,
        exercise_type: String,
        status: String,
        started_at: At,
        completed_at: Option<At>,
        duration_ms: Option<i32>,
        has_audio: bool,
        overall_score: Option<f64>,
        pronunciation_score: Option<f64>,
        fluency_score: Option<f64>,
        vocabulary_score: Option<f64>,
        grammar_score: Option<f64>,
        coherence_score: Option<f64>,
    }
}

/// Every answer, newest first; one the learner deleted is gone for them.
pub async fn list(cx: Cx, Query(which): Query<Which>) -> Result<Json<Vec<Summary>>> {
    const SQL: &str = "SELECT s.id, s.question_id, s.exercise_type, s.status, s.started_at, s.completed_at,
            r.duration_ms, r.id IS NOT NULL AS has_audio, a.overall_score, a.pronunciation_score, a.fluency_score,
            a.vocabulary_score, a.grammar_score, a.coherence_score
        FROM speaking_sessions s
        LEFT JOIN LATERAL (SELECT id, duration_ms FROM speaking_audio_assets
            WHERE session_id = s.id AND deleted_at IS NULL LIMIT 1) r ON true
        LEFT JOIN LATERAL (SELECT * FROM speaking_assessments
            WHERE session_id = s.id ORDER BY created_at DESC LIMIT 1) a ON true
        WHERE s.user_id = $1 AND s.failure_reason IS DISTINCT FROM $2 AND ($3::text IS NULL OR s.question_id = $3)
        ORDER BY s.started_at DESC";
    let (_, found) = together!(Open::to(&cx), cx.db.all(SQL, &[&cx.user.id, &DELETED, &which.question_id]))?;
    Ok(Json(found))
}

record! {
    #[derive(Serialize)]
    struct Audio {
        mime_type: String,
        byte_size: i32,
        duration_ms: Option<i32>,
        sample_rate: Option<i32>,
        uploaded_at: At,
    }
}

#[derive(Deserialize, Serialize)]
struct Phoneme {
    phoneme: String,
    accuracy_score: f64,
}

#[derive(Deserialize, Serialize)]
struct Pronounced {
    word: String,
    accuracy_score: f64,
    #[serde(default = "none")]
    error_type: String,
    #[serde(default)]
    phonemes: Option<Vec<Phoneme>>,
}

fn none() -> String {
    "None".to_owned()
}

record! {
    #[derive(Serialize)]
    struct Item {
        category: String,
        severity: String,
        original_text: Option<String>,
        corrected_text: Option<String>,
        explanation: Option<String>,
    }
}

#[derive(Serialize)]
struct Assessment {
    id: Uuid,
    transcript: String,
    transcript_words: Box<RawValue>,
    pronunciation_score: Option<f64>,
    fluency_score: Option<f64>,
    vocabulary_score: Option<f64>,
    grammar_score: Option<f64>,
    coherence_score: Option<f64>,
    overall_score: Option<f64>,
    pronunciation_words: Vec<Pronounced>,
    feedback_items: Vec<Item>,
    /// What each score rests on, for the screens to explain it: passed through as it was kept.
    evidence: Box<RawValue>,
    created_at: At,
}

impl Assessment {
    fn read(row: &Row, feedback_items: Vec<Item>) -> Result<Self> {
        let raw = |name: &str| Ok::<_, Error>(RawValue::from_string(row.try_get(name)?)?);
        let words: Option<Value> = row.try_get("pronounced")?;
        let words = words.map(serde_json::from_value::<Option<Vec<Pronounced>>>).transpose()?.flatten();
        let mut words = words.unwrap_or_default();
        words.iter_mut().for_each(|word| _ = word.phonemes.get_or_insert_default());
        Ok(Self {
            id: row.try_get("id")?,
            transcript: row.try_get("transcript")?,
            transcript_words: raw("words")?,
            pronunciation_score: row.try_get("pronunciation_score")?,
            fluency_score: row.try_get("fluency_score")?,
            vocabulary_score: row.try_get("vocabulary_score")?,
            grammar_score: row.try_get("grammar_score")?,
            coherence_score: row.try_get("coherence_score")?,
            overall_score: row.try_get("overall_score")?,
            pronunciation_words: words,
            feedback_items,
            evidence: raw("rests_on")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

#[derive(Serialize)]
pub struct Detail {
    #[serde(flatten)]
    session: Session,
    audio: Option<Audio>,
    assessment: Option<Assessment>,
    /// Failed on our side with the recording kept: it can be assessed again (ADR 0102).
    can_retry: bool,
}

/// All of one answer, in one trip. Someone else's looks exactly like one that does not exist.
async fn read(cx: &Cx, id: Uuid) -> Result<Detail> {
    const SESSION: &str =
        concat!("SELECT ", session!(), " FROM speaking_sessions s WHERE s.id = $1 AND s.user_id = $2");
    const AUDIO: &str = "SELECT mime_type, byte_size, duration_ms, sample_rate, uploaded_at
        FROM speaking_audio_assets WHERE session_id = $1 AND deleted_at IS NULL LIMIT 1";
    const ASSESSED: &str = "SELECT *, transcript_words::text AS words, evidence::text AS rests_on,
            evidence->'azure_pa'->'words' AS pronounced
        FROM (SELECT id, transcript, transcript_words, pronunciation_score, fluency_score, vocabulary_score,
            grammar_score, coherence_score, overall_score, evidence, created_at
            FROM speaking_assessments WHERE session_id = $1 ORDER BY created_at DESC LIMIT 1) a";
    const ITEMS: &str = "SELECT category, severity, original_text, corrected_text, explanation
        FROM speaking_feedback_items WHERE assessment_id =
            (SELECT id FROM speaking_assessments WHERE session_id = $1 ORDER BY created_at DESC LIMIT 1)";
    let db = &cx.db;
    let (session, audio, assessed, items) = together!(
        db.first::<Session>(SESSION, &[&id, &cx.user.id]),
        db.first::<Audio>(AUDIO, &[&id]),
        db.opt(ASSESSED, &[&id]),
        db.all::<Item>(ITEMS, &[&id]),
    )?;
    let session = session.ok_or_else(missing)?;
    let assessment = assessed.map(|row| Assessment::read(&row, items)).transpose()?;
    let failed_on_our_side = session.status == "failed" && ours(session.failure_reason.as_deref());
    let can_retry = failed_on_our_side && audio.is_some() && assessment.is_none();
    Ok(Detail { session, audio, assessment, can_retry })
}

pub async fn show(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Detail>> {
    let (_, detail) = together!(Open::to(&cx), read(&cx, id))?;
    Ok(Json(detail))
}

/// The same recording assessed again, after a failure on our side. No limit of its own: it is
/// refused once the answer is assessed.
pub async fn retry(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Detail>> {
    let (_, before) = together!(Open::to(&cx), read(&cx, id))?;
    if !before.can_retry || queue::again(&cx.db, id, At(cx.now)).await? == 0 {
        let message = "This answer cannot be assessed again; record it anew.";
        return Err(Error::conflict("session_not_retryable", message));
    }
    cx.app.waiting.notify_one();
    Ok(Json(read(&cx, id).await?))
}

/// What browsers record, by the kind before `;`.
fn is_accepted(kind: &str) -> bool {
    let (kind, codec) = kind.split_once(';').unwrap_or((kind, ""));
    match kind {
        "audio/webm" | "audio/ogg" => matches!(codec, "" | "codecs=opus"),
        "audio/mp4" => matches!(codec, "" | "codecs=mp4a.40.2"),
        "audio/mpeg" | "audio/wav" | "audio/x-wav" => codec.is_empty(),
        _ => false,
    }
}

fn checked(recording: Recording) -> Result<Recording> {
    let wrong = |code, message| Err(Error::new(400, code, message));
    if !is_accepted(&recording.kind) {
        return wrong("unsupported_audio_mime", "Unsupported audio type");
    }
    if recording.content.is_empty() {
        return wrong("empty_audio", "Audio file is empty.");
    }
    if recording.duration_ms.is_some_and(|ms| !(0..=LONGEST_MS).contains(&ms)) {
        return Err(Error::invalid("invalid_request", "Invalid fields: duration_ms"));
    }
    if recording.sample_rate.is_some_and(|rate| !(4_000..=96_000).contains(&rate)) {
        return wrong("invalid_sample_rate", "Reported sample rate is out of range.");
    }
    Ok(recording)
}

pub async fn upload(mut cx: Cx, Path(id): Path<Uuid>, form: Multipart) -> Result<Json<Detail>> {
    const STATUS: &str = "SELECT status FROM speaking_sessions WHERE id = $1 AND user_id = $2";
    let already = || Error::conflict("session_not_recordable", "Session is already uploaded or processed.");
    let (_, session) = together!(Open::to(&cx), cx.db.opt(STATUS, &[&id, &cx.user.id]))?;
    if session.ok_or_else(missing)?.try_get::<_, String>(0)? != "created" {
        return Err(already());
    }
    let (storage, most, me) = (cx.app.storage()?, cx.settings.speaking_max_audio_bytes, cx.user.id);
    let kept = async {
        let recording = checked(Recording::read(form, most).await?)?;
        let path = format!("{me}/{id}{}", extension(&recording.kind));
        let size = recording.content.len() as i32;
        storage.put(&path, recording.content, &recording.kind).await?;
        Ok((path, recording.kind, size, recording.duration_ms, recording.sample_rate))
    };
    let (path, kind, size, duration, rate) = cx.outside(kept).await?;
    // The recording and the work it waits for, or neither; sent twice, only the first counts.
    const KEEP: &str = "WITH taken AS (
            UPDATE speaking_sessions SET status = 'uploaded' WHERE id = $1 AND status = 'created' RETURNING id
        ), kept AS (
            INSERT INTO speaking_audio_assets (id, session_id, storage_mode, storage_path, mime_type, byte_size,
                duration_ms, sample_rate, uploaded_at, expires_at)
            SELECT $2::uuid, id, $3::text, $4::text, $5::text, $6::int, $7::int, $8::int, $9::timestamptz,
                $9::timestamptz + interval '30 days' FROM taken
        ), asked AS (
            INSERT INTO speaking_jobs (id, session_id, kind, status, not_before)
            SELECT $2::uuid, id, 'assess', 'pending', $9::timestamptz FROM taken
            ON CONFLICT (session_id, kind) DO NOTHING
        ) SELECT 1 FROM taken";
    let (mode, now) = (&cx.settings.speaking_storage_mode, At(cx.now));
    let params: [slovar_kit::db::Param<'_>; 9] =
        [&id, &Uuid::new_v4(), mode, &path, &kind, &size, &duration, &rate, &now];
    cx.db.opt(KEEP, &params).await?.ok_or_else(already)?;
    cx.app.waiting.notify_one();
    Ok(Json(read(&cx, id).await?))
}

/// The learner's own recording, to listen to again.
pub async fn audio(cx: Cx, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Response> {
    const SQL: &str = "SELECT a.storage_path, a.mime_type FROM speaking_sessions s
        LEFT JOIN speaking_audio_assets a ON a.session_id = s.id AND a.deleted_at IS NULL
        WHERE s.id = $1 AND s.user_id = $2 LIMIT 1";
    let (_, row) = together!(Open::to(&cx), cx.db.opt(SQL, &[&id, &cx.user.id]))?;
    let row = row.ok_or_else(missing)?;
    let none = || Error::missing("audio_not_available", "This attempt has no recording.");
    let path: String = row.try_get::<_, Option<String>>(0)?.ok_or_else(none)?;
    let kind: String = row.try_get(1)?;
    let storage = cx.app.storage()?;
    drop(cx);
    let kind = kind.split(';').next().unwrap_or("audio/webm").trim();
    storage.answer(&path, kind, "private, max-age=3600", &headers).await
}

/// The recording goes for good; what is left of the answer says only that it was deleted.
pub async fn remove(mut cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    const PATHS: &str = "SELECT a.storage_path FROM speaking_sessions s
        LEFT JOIN speaking_audio_assets a ON a.session_id = s.id AND a.deleted_at IS NULL
        WHERE s.id = $1 AND s.user_id = $2";
    const GONE: &str = "WITH audio AS (
            UPDATE speaking_audio_assets SET deleted_at = $2 WHERE session_id = $1 AND deleted_at IS NULL
        ) UPDATE speaking_sessions SET status = 'failed', failure_reason = $3, completed_at = $2 WHERE id = $1";
    let (_, paths) = together!(Open::to(&cx), cx.db.column::<Option<String>>(PATHS, &[&id, &cx.user.id]))?;
    if paths.is_empty() {
        return Err(missing());
    }
    let paths: Vec<String> = paths.into_iter().flatten().collect();
    let storage = cx.app.storage()?;
    cx.outside(storage.remove(&paths)).await?;
    cx.db.run(GONE, &[&id, &At(cx.now), &DELETED]).await?;
    Ok(StatusCode::NO_CONTENT)
}
