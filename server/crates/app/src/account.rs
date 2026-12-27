//! Deleting an account and everything in it (ADR 0043).

use crate::groups;
use axum::Router;
use axum::http::StatusCode;
use axum::routing::delete;
use slovar_kit::auth::require_recent;
use slovar_kit::storage::Storage;
use slovar_kit::{App, Cx, Error, Result, log};
use std::time::Duration;

pub fn routes() -> Router<App> {
    Router::new().route("/api/me", delete(delete_me))
}

/// The login first: a retry finds it already gone, which counts as deleted, so a failure at any
/// point can be tried again with the token still valid. Then their recordings, and the learner's row, and everything
/// that points at it goes with it; their groups pass to the next member first, and decks nobody
/// else has go last.
async fn delete_me(mut cx: Cx) -> Result<StatusCode> {
    require_recent(&cx.settings, cx.signed_in)?;
    if cx.settings.jwt {
        let (app, subject) = (cx.app.clone(), cx.user.auth_subject.clone());
        cx.outside(delete_login(&app, &subject)).await?;
    }
    const VOICE: &str = "SELECT a.storage_path FROM speaking_audio_assets a
            JOIN speaking_sessions s ON s.id = a.session_id WHERE s.user_id = $1 AND a.deleted_at IS NULL
        UNION ALL SELECT audio_path FROM shadowing_attempts WHERE user_id = $1 AND audio_path <> ''";
    let recordings: Vec<String> = cx.db.column(VOICE, &[&cx.user.id]).await?;
    if !recordings.is_empty() {
        let storage = cx.app.storage()?;
        cx.outside(async { remove_all(&storage, &recordings).await }).await?;
    }
    const OWN: &str = "SELECT id FROM decks WHERE owner_id = $1";
    // One given to a group stays with it, and so does one somebody learned from: their progress
    // points at its words.
    const UNSHARED: &str = "DELETE FROM decks d WHERE d.id = ANY($1)
        AND NOT EXISTS (SELECT 1 FROM deck_assignments a WHERE a.deck_id = d.id)
        AND NOT EXISTS (SELECT 1 FROM words w WHERE w.owner_deck_id = d.id AND (
            EXISTS (SELECT 1 FROM user_word_progress p WHERE p.word_id = w.id)
            OR EXISTS (SELECT 1 FROM spelling_progress p WHERE p.word_id = w.id)
            OR EXISTS (SELECT 1 FROM review_attempts p WHERE p.word_id = w.id)))";
    // A phone still signed in can't bring the account back: remembered longer than any token lives.
    const REMEMBER: &str = "WITH old AS (DELETE FROM deleted_logins WHERE deleted_at < now() - interval '1 day')
        INSERT INTO deleted_logins (auth_subject, deleted_at) VALUES ($1, now())
        ON CONFLICT (auth_subject) DO UPDATE SET deleted_at = excluded.deleted_at";
    let db = &cx.db;
    db.begin();
    let decks: Vec<String> = db.column(OWN, &[&cx.user.id]).await?;
    groups::leave_all(db, cx.user.id).await?;
    db.run("DELETE FROM users WHERE id = $1", &[&cx.user.id]).await?;
    db.run(UNSHARED, &[&decks]).await?;
    if cx.settings.jwt {
        db.run(REMEMBER, &[&cx.user.auth_subject]).await?;
    }
    db.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The storage takes at most a thousand names at once.
async fn remove_all(storage: &Storage, paths: &[String]) -> Result<()> {
    for some in paths.chunks(500) {
        storage.remove(some).await?;
    }
    Ok(())
}

/// Removes a login from Supabase: the one call that needs its secret key.
async fn delete_login(app: &App, subject: &str) -> Result<()> {
    let settings = app.settings();
    let failed = |why: String| {
        log::error("a login could not be deleted", &[("why", why.into())]);
        Error::new(503, "account_delete_failed", "The account could not be deleted, try again")
    };
    let Some(key) = settings.supabase_secret_key.as_deref() else {
        return Err(failed("SUPABASE_SECRET_KEY is not set".into()));
    };
    let mut url = reqwest::Url::parse(&settings.auth_admin_url()).map_err(|_| failed("no address".into()))?;
    if let Ok(mut path) = url.path_segments_mut() {
        path.extend(["admin", "users", subject.trim_start_matches("supabase|")]);
    }
    let answer = app.web.delete(url).header("apikey", key).timeout(Duration::from_secs(5)).send().await;
    // Never the address: it names the learner, and the log outlives them.
    match answer.map(|answer| answer.status()) {
        Ok(status) if status.is_success() || status == 404 => Ok(()),
        Ok(status) => Err(failed(format!("Supabase answered {status}"))),
        Err(error) => Err(failed(error.without_url().to_string())),
    }
}
