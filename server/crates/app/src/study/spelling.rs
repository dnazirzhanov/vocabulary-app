//! What a learner has to spell in one deck, and where they stand (ADR 0026, 0056).

use super::shelf::introduction;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;
use slovar_core::days;
use slovar_core::ladder::{Overview, Spelled, Words};
use slovar_kit::auth::User;
use slovar_kit::{At, Db, Result, record, together};
use uuid::Uuid;

record! {
    struct Rung { word_id: String, rung: i16, due_at: At, last_spelled_at: At }
}

pub async fn load(db: &Db, user: &User, deck_id: &str, now: Timestamp, zone: &TimeZone) -> Result<Words> {
    let (start, end) = days::day_bounds(days::local_date(now, zone), zone);
    let (from, to) = (At(start), At(end));
    let (met, today, rungs, deck) = together!(
        db.column(MET, &[&user.id, &deck_id]),
        db.column(TODAY, &[&user.id, &deck_id, &from, &to]),
        db.all::<Rung>(LADDER, &[&user.id, &deck_id]),
        db.column("SELECT word_id FROM deck_words WHERE deck_id = $1 ORDER BY position", &[&deck_id]),
    )?;
    let ladder_order = rungs.iter().map(|rung| rung.word_id.clone()).collect();
    let spelled =
        |r: Rung| (r.word_id, Spelled { rung: r.rung, due_at: r.due_at.0, last_spelled_at: r.last_spelled_at.0 });
    Ok(Words { met, today, ladder: rungs.into_iter().map(spelled).collect(), ladder_order, today_start: start, deck })
}

#[derive(Serialize)]
pub struct Standing {
    #[serde(flatten)]
    seen: Overview,
    paused: Option<Paused>,
}

record! {
    /// A spelling left unfinished: resumed where it stopped.
    #[derive(Serialize)]
    struct Paused { spelled: i64, right: i64, total: i32 }
}

/// Where the deck's spelling stands. `finishing`: a session being completed, no longer open.
pub async fn standing(
    db: &Db,
    user: &User,
    deck_id: &str,
    now: Timestamp,
    zone: &TimeZone,
    finishing: Option<Uuid>,
) -> Result<Standing> {
    let (words, paused) =
        together!(load(db, user, deck_id, now, zone), db.first::<Paused>(PAUSED, &[&user.id, &deck_id, &finishing]),)?;
    Ok(Standing { seen: words.overview(now), paused })
}

const MET: &str =
    "SELECT p.word_id FROM user_word_progress p JOIN deck_words w ON w.word_id = p.word_id AND w.deck_id = $2
    WHERE p.user_id = $1 ORDER BY p.introduced_at, p.word_id";

/// Answers are stored in the order given, so the first one's id is the learning order.
const TODAY: &str = concat!(
    "SELECT r.word_id FROM review_attempts r JOIN deck_words w ON w.word_id = r.word_id AND w.deck_id = $2
    WHERE r.user_id = $1 AND r.answered_at >= $3 AND r.answered_at < $4 AND ",
    introduction!(),
    " GROUP BY r.word_id ORDER BY min(r.id)"
);

const LADDER: &str = "SELECT p.word_id, p.rung, p.due_at, p.last_spelled_at
    FROM spelling_progress p JOIN deck_words w ON w.word_id = p.word_id AND w.deck_id = $2
    WHERE p.user_id = $1 ORDER BY w.position";

/// New words met in a session's deck since it began: a spelling left before them starts afresh,
/// with them first (ADR 0064). `s` is the session.
macro_rules! met_since {
    () => {
        "EXISTS (SELECT 1 FROM user_word_progress p JOIN deck_words w ON w.word_id = p.word_id
            WHERE w.deck_id = s.deck_id AND p.user_id = s.user_id AND p.introduced_at > s.started_at)"
    };
}
pub(crate) use met_since;

const PAUSED: &str = concat!(
    "SELECT count(r.id) AS spelled, count(*) FILTER (WHERE r.correct) AS right, jsonb_array_length(s.plan) AS total
    FROM learning_sessions s LEFT JOIN review_attempts r ON r.session_id = s.id
    WHERE s.user_id = $1 AND s.deck_id = $2 AND s.origin = 'server' AND s.kind = 'spelling'
        AND s.completed_at IS NULL AND s.set_aside_at IS NULL AND s.id IS DISTINCT FROM $3 AND NOT ",
    met_since!(),
    " GROUP BY s.id"
);
