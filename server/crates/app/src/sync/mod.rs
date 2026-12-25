//! Sync of personal decks and settings (ADR 0061), and of answers given on the device (ADR 0062).
//!
//! A device changes things without a connection and sends the changes later as operations. Each is
//! applied once: its id is recorded with its result, so a retry gets the same answer and changes
//! nothing. Edits name the values they were made against: a change made elsewhere since is
//! reported as a conflict, never overwritten. Deletion wins over an edit; what was deleted is
//! remembered 90 days, and a device away longer must pull everything again first.
//!
//! The rules of the decks themselves are the functions the app's own routes use.

mod ops;
mod pull;

use crate::study::device::Desk;
use axum::routing::{get, post};
use axum::{Json, Router};
use jiff::{SignedDuration, Timestamp};
use ops::{Done, Op};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, log};
use std::collections::HashMap;
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().route("/api/sync/push", post(push)).route("/api/sync/decks", get(pull::pull))
}

/// How long deletions and applied operations are remembered.
const KEPT: SignedDuration = SignedDuration::from_hours(90 * 24);
const MOST: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Push {
    ops: Vec<Op>,
    /// When this device last pulled.
    pulled_at: Option<At>,
}

#[derive(Serialize)]
struct Pushed {
    /// As recorded: an operation sent again gets the very same.
    results: Vec<Box<RawValue>>,
}

/// A device's changes, applied in the order made, all in one transaction. One that is refused
/// undoes only itself.
async fn push(mut cx: Cx, Body(body): Body<Push>) -> Result<Json<Pushed>> {
    if !(1..=MOST).contains(&body.ops.len()) {
        return Err(Error::invalid("invalid_request", "Invalid fields: ops"));
    }
    if body.pulled_at.is_none_or(|pulled| cx.now.duration_since(pulled.0) > KEPT) {
        return Err(Error::conflict("resync_required", "Pull everything again before sending changes"));
    }
    cx.db.begin();
    // One push of mine at a time: the same operations sent twice at once are applied once.
    crate::decks::write::lock_owner(&cx.db, cx.user.id).await?;
    let ids: Vec<Uuid> = body.ops.iter().map(Op::id).collect();
    const DONE: &str = "SELECT op_id, result FROM sync_ops WHERE user_id = $1 AND op_id = ANY($2)";
    let rows = cx.db.rows(DONE, &[&cx.user.id, &ids]).await?;
    let done = rows.iter().map(|row| Ok((row.try_get(0)?, row.try_get::<_, Jsonb<Box<RawValue>>>(1)?.0)));
    let mut done: HashMap<Uuid, Box<RawValue>> = done.collect::<Result<_>>()?;
    drop(rows);

    let mut desk: Option<Desk> = None;
    let mut new = (Vec::new(), Vec::new());
    let mut results = Vec::with_capacity(ids.len());
    for (place, op) in body.ops.iter().enumerate() {
        if let Some(result) = done.get(&op.id()) {
            results.push(result.clone());
            continue;
        }
        let result = serde_json::value::to_raw_value(&apply(&mut cx, &body.ops[place..], &mut desk).await?)?;
        done.insert(op.id(), result.clone());
        new.0.push(op.id());
        new.1.push(Jsonb(result.clone()));
        results.push(result);
    }
    const RECORD: &str = "INSERT INTO sync_ops (user_id, op_id, result, applied_at)
        SELECT $1, op_id, result, $4 FROM unnest($2::uuid[], $3::jsonb[]) AS n (op_id, result)";
    if !new.0.is_empty() {
        cx.db.run(RECORD, &[&cx.user.id, &new.0, &new.1, &At(cx.now)]).await?;
    }
    cx.db.commit().await?;
    Ok(Json(Pushed { results }))
}

/// Applies the first of `ops`; the others tell what is worth reading ahead.
async fn apply(cx: &mut Cx, ops: &[Op], desk: &mut Option<Desk>) -> Result<Done> {
    let op = &ops[0];
    cx.db.savepoint().await?;
    let before = cx.user.clone();
    let applied = ops::apply(cx, ops, desk).await;
    let code = match applied {
        Ok(done) => return Ok(done),
        Err(error) => {
            // Said in the log by kind and reason only, never the content: «did it arrive?» has an
            // answer there. A fault of ours is refused too, so it can't fail every push and hold
            // back all of this device's later changes for good.
            let code = if error.status >= 500 { "server_error".into() } else { error.code.clone() };
            let kind = op.kind();
            if error.status >= 500 {
                log::error("sync operation failed", &[("kind", kind.into()), ("detail", error.to_string().into())]);
            } else {
                log::info("sync operation refused", &[("kind", kind.into()), ("code", error.code.into())]);
            }
            code
        }
    };
    cx.user = before;
    *desk = None;
    // If the database itself is gone, this fails too, and so does the push: the device keeps its
    // changes and sends them again.
    cx.db.back_to_savepoint().await?;
    Ok(Done::rejected(op.id(), code))
}

/// Deletions and applied operations older than the window; devices away longer resync.
pub async fn forget_old(db: &Db, now: Timestamp) -> Result<u64> {
    let before = At(now - KEPT);
    let gone = db.run("DELETE FROM sync_tombstones WHERE deleted_at < $1", &[&before]).await?;
    Ok(gone + db.run("DELETE FROM sync_ops WHERE applied_at < $1", &[&before]).await?)
}
