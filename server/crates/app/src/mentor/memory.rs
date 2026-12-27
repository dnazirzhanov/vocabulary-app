//! What the mentor remembers (ADR 0075), so a new chat doesn't start from zero: facts the learner
//! confirmed or wrote, the timeline of their plan, and a line about each earlier chat. The learner
//! sees and edits all of it.

use super::{Learner, open_to};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slovar_kit::input::{Path, Text};
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, record, together};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/mentor/memory", get(show))
        .route("/api/mentor/memory/facts", post(add))
        .route("/api/mentor/memory/facts/{id}", put(change).delete(forget))
}

const MAX_FACTS: i64 = 60;
const IN_PROMPT: i64 = 6;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Why,
    Likes,
    Dislikes,
    Constraint,
    Energy,
    Word,
    Other,
}

impl Kind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Why => "why",
            Self::Likes => "likes",
            Self::Dislikes => "dislikes",
            Self::Constraint => "constraint",
            Self::Energy => "energy",
            Self::Word => "word",
            Self::Other => "other",
        }
    }
}

record! {
    #[derive(Serialize)]
    struct Fact { id: Uuid, kind: String, text: String, source: String, created_at: At }
}

record! {
    #[derive(Serialize)]
    struct Happened { at: At, kind: String, note: Value }
}

#[derive(Serialize)]
struct Memory {
    facts: Vec<Fact>,
    timeline: Vec<Happened>,
}

const FACTS: &str = "SELECT id, kind, text, source, created_at FROM learner_facts
    WHERE user_id = $1 AND superseded_at IS NULL ORDER BY created_at";

async fn all(cx: &Cx) -> Result<Json<Memory>> {
    const TIMELINE: &str = "SELECT at, kind, note FROM mentor_timeline WHERE user_id = $1 ORDER BY at DESC LIMIT 50";
    let (facts, timeline) = together!(cx.db.all(FACTS, &[&cx.user.id]), cx.db.all(TIMELINE, &[&cx.user.id]))?;
    Ok(Json(Memory { facts, timeline }))
}

async fn show(cx: Cx) -> Result<Json<Memory>> {
    open_to(&cx)?;
    all(&cx).await
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    /// The mentor's «Запомнить?», tapped.
    Chat,
    /// Written on the page.
    #[default]
    User,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FactIn {
    kind: Kind,
    text: Text<1, 200>,
    #[serde(default)]
    source: Source,
}

/// Said twice, or tapped twice, it is one fact.
async fn save(cx: &Cx, fact: &FactIn, source: &str) -> Result<()> {
    const STANDS: &str = "SELECT count(*) AS facts, count(*) FILTER (WHERE lower(text) = lower($2)) > 0 AS known
        FROM learner_facts WHERE user_id = $1 AND superseded_at IS NULL";
    const ADD: &str = "INSERT INTO learner_facts (id, user_id, kind, text, source, created_at)
        VALUES ($1, $2, $3, $4, $5, $6)";
    let text = fact.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let row = cx.db.one(STANDS, &[&cx.user.id, &text]).await?;
    if row.try_get::<_, i64>("facts")? >= MAX_FACTS {
        return Err(Error::conflict("too_many_facts", "Remove a fact before adding another"));
    }
    if !row.try_get::<_, bool>("known")? {
        let (id, now) = (Uuid::new_v4(), At(cx.now));
        cx.db.run(ADD, &[&id, &cx.user.id, &fact.kind.code(), &text, &source, &now]).await?;
    }
    Ok(())
}

async fn add(cx: Cx, Body(fact): Body<FactIn>) -> Result<Json<Memory>> {
    open_to(&cx)?;
    save(&cx, &fact, if matches!(fact.source, Source::Chat) { "chat" } else { "user" }).await?;
    all(&cx).await
}

fn missing() -> Error {
    Error::missing("fact_not_found", "No such fact")
}

/// A changed fact replaces the old one, which is kept as superseded.
async fn change(cx: Cx, Path(id): Path<Uuid>, Body(fact): Body<FactIn>) -> Result<Json<Memory>> {
    const OLD: &str =
        "UPDATE learner_facts SET superseded_at = $3 WHERE id = $1 AND user_id = $2 AND superseded_at IS NULL";
    open_to(&cx)?;
    cx.db.begin();
    if cx.db.run(OLD, &[&id, &cx.user.id, &At(cx.now)]).await? == 0 {
        return Err(missing());
    }
    save(&cx, &fact, "user").await?;
    cx.db.commit().await?;
    all(&cx).await
}

/// Forgetting is deleting: the learner asked for it to be gone.
async fn forget(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Memory>> {
    const SQL: &str = "DELETE FROM learner_facts WHERE id = $1 AND user_id = $2 AND superseded_at IS NULL";
    open_to(&cx)?;
    match cx.db.run(SQL, &[&id, &cx.user.id]).await? {
        0 => Err(missing()),
        _ => all(&cx).await,
    }
}

/// Something happened with the plan.
pub async fn note(who: Learner<'_>, kind: &str, details: &Value) -> Result<()> {
    const SQL: &str = "INSERT INTO mentor_timeline (id, user_id, at, kind, note) VALUES ($1, $2, $3, $4, $5)";
    who.db.run(SQL, &[&Uuid::new_v4(), &who.user.id, &At(who.now), &kind, details]).await?;
    Ok(())
}

/// The details of an event in words, in the order they are kept; what is empty is left out.
macro_rules! told {
    () => {
        "coalesce((SELECT string_agg(key || '=' || value, ', ' ORDER BY n) FROM jsonb_each_text(note)
            WITH ORDINALITY AS e(key, value, n) WHERE value <> ''), '')"
    };
}

record! {
    struct Event { at: At, kind: String, details: String }
}

impl Event {
    fn line(&self, zone: &TimeZone) -> String {
        let when = zone.to_datetime(self.at.0).strftime("%a %d %b");
        let details = if self.details.is_empty() { String::new() } else { format!(" ({})", self.details) };
        format!("{when}: {}{details}", self.kind)
    }
}

/// What the mentor knows, for the prompt; empty when nothing is known.
pub async fn block(who: Learner<'_>, current: Uuid) -> Result<String> {
    const EVENTS: &str = concat!(
        "SELECT at, kind, ",
        told!(),
        " AS details FROM mentor_timeline WHERE user_id = $1 ORDER BY at DESC LIMIT $2"
    );
    const EARLIER: &str = "SELECT title, summary FROM mentor_conversations
        WHERE user_id = $1 AND summary IS NOT NULL AND id <> $2 ORDER BY updated_at DESC LIMIT 3";
    let (db, me) = (who.db, &who.user.id);
    let (facts, events, earlier) = together!(
        db.all::<Fact>(FACTS, &[me]),
        db.all::<Event>(EVENTS, &[me, &IN_PROMPT]),
        db.rows(EARLIER, &[me, &current]),
    )?;
    let mut lines: Vec<String> = Vec::new();
    if !facts.is_empty() {
        lines.push("What the learner told you about themselves (use it; never invent more):".into());
        lines.extend(facts.iter().map(|fact| format!("  - [{}] {}", fact.kind, fact.text)));
    }
    if !events.is_empty() {
        lines.push("What happened with their plan lately (newest first):".into());
        lines.extend(events.iter().map(|event| format!("  - {}", event.line(who.zone))));
    }
    if !earlier.is_empty() {
        lines.push("Earlier chats, in short:".into());
        for row in &earlier {
            lines.push(format!("  - «{}»: {}", row.try_get::<_, String>(0)?, row.try_get::<_, String>(1)?));
        }
    }
    Ok(lines.join("\n"))
}

/// Facts, events and chats that mention `query`; a word's ending doesn't matter.
pub async fn search(who: Learner<'_>, query: &str) -> Result<Value> {
    const FOUND: &str = "SELECT kind, text FROM learner_facts
        WHERE user_id = $1 AND superseded_at IS NULL AND text ILIKE ANY($2)";
    const CHATS: &str = "SELECT title, coalesce(summary, '') FROM mentor_conversations
        WHERE user_id = $1 AND (summary ILIKE ANY($2) OR title ILIKE ANY($2)) LIMIT 5";
    const EVENTS: &str = concat!(
        "SELECT * FROM (SELECT at, kind, ",
        told!(),
        " AS details FROM mentor_timeline WHERE user_id = $1 ORDER BY at DESC LIMIT 100) e
        WHERE kind || ' ' || details ILIKE ANY($2) LIMIT 8"
    );
    let long: Vec<&str> = query.split_whitespace().filter(|word| word.chars().count() >= 3).take(5).collect();
    let words = if long.is_empty() { vec![query] } else { long };
    let like = |text: String| format!("%{}%", text.replace(['%', '_', '\\'], " "));
    let stem = |word: &&str| {
        let letters = word.chars().count();
        like(word.chars().take(if letters > 4 { letters - 1 } else { letters }).collect())
    };
    let stems: Vec<String> = words.iter().map(stem).collect();
    let starts: Vec<String> = words.iter().map(|word| like(word.chars().take(4).collect())).collect();
    let (db, me) = (who.db, &who.user.id);
    let (facts, chats, events) = together!(
        db.rows(FOUND, &[me, &stems]),
        db.rows(CHATS, &[me, &stems]),
        db.all::<Event>(EVENTS, &[me, &starts])
    )?;
    let pairs = |rows: &[slovar_kit::db::Row], shape: fn(&str, &str) -> String| -> Result<Vec<String>> {
        rows.iter().map(|row| Ok(shape(row.try_get(0)?, row.try_get(1)?))).collect()
    };
    Ok(json!({
        "facts": pairs(&facts, |kind, text| format!("[{kind}] {text}"))?,
        "chats": pairs(&chats, |title, summary| format!("«{title}»: {summary}"))?,
        "events": events.iter().map(|event| event.line(who.zone)).collect::<Vec<_>>(),
    }))
}

/// A chat is summarised once it has this many messages, and again every this many more.
const SUMMARY_EVERY: i64 = 6;

/// The chat's last messages if it is time to say in a line what it was about.
pub async fn to_summarise(db: &Db, conversation: Uuid) -> Result<Option<String>> {
    const SQL: &str = "WITH said AS (SELECT role, content, created_at FROM mentor_messages WHERE conversation_id = $1)
        SELECT string_agg(role || ': ' || left(content, 400), E'\\n' ORDER BY created_at)
        FROM (SELECT * FROM said ORDER BY created_at DESC LIMIT 30) last
        HAVING (SELECT count(*) FROM said) - coalesce(
            (SELECT summarized_messages FROM mentor_conversations WHERE id = $1), 0) >= $2";
    Ok(db.column::<Option<String>>(SQL, &[&conversation, &SUMMARY_EVERY]).await?.into_iter().next().flatten())
}

pub async fn save_summary(db: &Db, conversation: Uuid, summary: &str) -> Result<()> {
    const SQL: &str = "UPDATE mentor_conversations SET summary = left($2, 600), summarized_messages =
        (SELECT count(*) FROM mentor_messages WHERE conversation_id = $1) WHERE id = $1";
    db.run(SQL, &[&conversation, &summary.trim()]).await?;
    Ok(())
}
