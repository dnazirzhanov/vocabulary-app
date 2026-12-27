//! Chats with the mentor (ADR 0072). An answer streams as events: the chat it went to, then tool
//! steps and text as they happen; then it is kept, with its cards. A learner who closes the page
//! midway finds the whole answer when they come back.

use super::lookups::Args;
use super::prompt::{self, Facts};
use super::tools::{self, PlanItem, TOOLS};
use super::{Learner, demo, markup, memory, open_to, record};
use crate::ai::{self, Failure};
use crate::locale::texts;
use axum::body::Body as Stream;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slovar_kit::input::{Path, Text};
use slovar_kit::limits::{DAY, Limit};
use slovar_kit::{App, At, Body, Cx, Db, Error, Result, Settings, log, record, together};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/mentor/status", get(status))
        .route("/api/mentor/history", get(history).delete(clear))
        .route("/api/mentor/chat", post(answer))
        .route("/api/mentor/chat/stream", post(stream))
        .route("/api/mentor/conversations", get(list))
        .route("/api/mentor/conversations/{id}", patch(rename).delete(remove))
        .route("/api/mentor/conversations/{id}/messages", get(messages))
}

const LIMIT: Limit = Limit {
    name: "mentor_chats",
    window: DAY,
    code: "mentor_chat_limit",
    message: "Too many mentor chats today; try again tomorrow",
};
/// The last turns the model reads.
const CONTEXT_MESSAGES: i64 = 20;
/// A lookup, then often a component, then the answer (ADR 0079).
const MAX_TOOL_ROUNDS: usize = 4;
const WAITS: Duration = Duration::from_secs(180);

fn left(cx: &Cx) -> usize {
    cx.settings.mentor_chats_per_day.saturating_sub(cx.app.limits.used(&LIMIT, cx.user.id))
}

#[derive(Serialize)]
struct StatusOut {
    chats_remaining: usize,
    chats_limit: usize,
}

async fn status(cx: Cx) -> Result<Json<StatusOut>> {
    open_to(&cx)?;
    Ok(Json(StatusOut { chats_remaining: left(&cx), chats_limit: cx.settings.mentor_chats_per_day }))
}

// --- chats ---

record! {
    #[derive(Clone, Serialize)]
    struct Conversation { id: Uuid, title: String, updated_at: At }
}

record! {
    #[derive(Serialize)]
    struct Message {
        role: String,
        content: String,
        created_at: At,
        /// The tool steps with their cards; the app before chats doesn't know them.
        #[serde(skip_serializing_if = "Option::is_none")]
        parts: Option<Value>,
    }
}

async fn list(cx: Cx) -> Result<Json<Vec<Conversation>>> {
    const SQL: &str = "SELECT id, title, updated_at FROM mentor_conversations WHERE user_id = $1
        ORDER BY updated_at DESC, created_at DESC LIMIT 100";
    open_to(&cx)?;
    Ok(Json(cx.db.all(SQL, &[&cx.user.id]).await?))
}

fn no_chat() -> Error {
    Error::missing("conversation_not_found", "No such conversation")
}

async fn mine(cx: &Cx, id: Uuid) -> Result<Conversation> {
    const SQL: &str = "SELECT id, title, updated_at FROM mentor_conversations WHERE id = $1 AND user_id = $2";
    cx.db.first(SQL, &[&id, &cx.user.id]).await?.ok_or_else(no_chat)
}

async fn latest(cx: &Cx) -> Result<Option<Conversation>> {
    const SQL: &str = "SELECT id, title, updated_at FROM mentor_conversations WHERE user_id = $1
        ORDER BY updated_at DESC LIMIT 1";
    cx.db.first(SQL, &[&cx.user.id]).await
}

/// In order, without a question whose answer never came.
async fn messages_of(db: &Db, conversation: Uuid) -> Result<Vec<Message>> {
    const SQL: &str = "SELECT role, content, created_at, coalesce(nullif(parts, 'null'::jsonb), '[]'::jsonb) AS parts FROM mentor_messages
        WHERE conversation_id = $1 ORDER BY created_at";
    let mut messages: Vec<Message> = db.all(SQL, &[&conversation]).await?;
    if messages.last().is_some_and(|message| message.role == "user") {
        messages.pop();
    }
    Ok(messages)
}

async fn messages(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<Vec<Message>>> {
    open_to(&cx)?;
    let (_, messages) = together!(mine(&cx, id), messages_of(&cx.db, id))?;
    Ok(Json(messages))
}

#[derive(Deserialize)]
struct ConversationIn {
    title: Text<1, 80>,
}

async fn rename(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<ConversationIn>) -> Result<Json<Conversation>> {
    const SQL: &str = "UPDATE mentor_conversations SET title = $3 WHERE id = $1 AND user_id = $2
        RETURNING id, title, updated_at";
    open_to(&cx)?;
    cx.db.first(SQL, &[&id, &cx.user.id, &&*body.title]).await?.map(Json).ok_or_else(no_chat)
}

async fn remove(cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    open_to(&cx)?;
    match cx.db.run("DELETE FROM mentor_conversations WHERE id = $1 AND user_id = $2", &[&id, &cx.user.id]).await? {
        0 => Err(no_chat()),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}

#[derive(Serialize)]
struct History {
    messages: Vec<Message>,
}

/// The app before chats shows one conversation: the latest's last 20 messages.
async fn history(cx: Cx) -> Result<Json<History>> {
    open_to(&cx)?;
    let mut messages = match latest(&cx).await? {
        Some(conversation) => messages_of(&cx.db, conversation.id).await?,
        None => Vec::new(),
    };
    messages.drain(..messages.len().saturating_sub(20));
    messages.iter_mut().for_each(|message| message.parts = None);
    Ok(Json(History { messages }))
}

async fn clear(cx: Cx) -> Result<StatusCode> {
    const SQL: &str = "WITH said AS (DELETE FROM mentor_messages WHERE user_id = $1)
        DELETE FROM mentor_conversations WHERE user_id = $1";
    open_to(&cx)?;
    cx.db.run(SQL, &[&cx.user.id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A chat's name from its first question: one line, cut at a word.
fn title_of(message: &str) -> String {
    const LONGEST: usize = 60;
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= LONGEST {
        return if flat.is_empty() { "…".into() } else { flat };
    }
    let cut: String = flat.chars().take(LONGEST).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(&*cut, |(whole, _)| whole))
}

async fn begin(cx: &Cx, message: &str) -> Result<Conversation> {
    const SQL: &str = "INSERT INTO mentor_conversations (id, user_id, title, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $4) RETURNING id, title, updated_at";
    let title = title_of(message);
    let made = cx.db.first(SQL, &[&Uuid::new_v4(), &cx.user.id, &title, &At(cx.now)]).await?;
    made.ok_or_else(|| Error::internal("no conversation made"))
}

// --- a question ---

#[derive(Deserialize)]
struct Question {
    message: Text<1, 500>,
    #[serde(default, deserialize_with = "plan")]
    plan: Option<Vec<PlanItem>>,
    tip_id: Option<String>,
    /// The chat to continue; `new_conversation` starts one. Neither: the latest goes on.
    conversation_id: Option<Uuid>,
    #[serde(default)]
    new_conversation: bool,
}

fn plan<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Vec<PlanItem>>, D::Error> {
    let plan = Option::<Vec<PlanItem>>::deserialize(from)?;
    let known = ["vocab", "spelling", "reading", "writing", "speaking"];
    match plan.iter().flatten().any(|item| !known.contains(&item.kind.as_str())) {
        true => Err(serde::de::Error::custom("an unknown kind")),
        false => Ok(plan),
    }
}

/// Without a model to ask: a canned reply, and the tools a question plainly asks for.
fn is_demo(settings: &Settings) -> bool {
    settings.mentor_chat_demo || (!has_key(settings) && !settings.production())
}

fn has_key(settings: &Settings) -> bool {
    settings.deepseek_api_key.as_deref().is_some_and(|key| !key.is_empty())
}

fn failed(failure: Failure) -> Error {
    match failure {
        Failure::NoKey => Error::new(503, "mentor_unavailable", "The mentor service is not configured"),
        Failure::WrongKey => Error::new(503, "mentor_unavailable", "The mentor service key is wrong"),
        Failure::Busy => Error::new(503, "mentor_busy", "The mentor service is busy"),
        Failure::NoCredit => Error::new(503, "mentor_no_credits", "The mentor account is out of credit"),
        Failure::Unanswered => Error::new(502, "mentor_failed", "The mentor service did not answer"),
    }
}

/// What the model reads: who the learner is, what the mentor remembers, the chat so far (each
/// question marked with when it was asked, so a time it mentions reads as then), the question.
async fn conversation_so_far(cx: &Cx, question: &Question, conversation: Option<Uuid>) -> Result<Vec<Value>> {
    const LAST: &str = "SELECT role, content, created_at, NULL::jsonb AS parts FROM mentor_messages
        WHERE conversation_id = $1 ORDER BY created_at DESC LIMIT $2";
    let who = Learner::of(cx);
    let id = conversation.unwrap_or_default();
    let (facts, known, last) =
        together!(Facts::load(who), memory::block(who, id), cx.db.all::<Message>(LAST, &[&id, &CONTEXT_MESSAGES]),)?;
    let mut system = prompt::system(who, &facts, question.plan.as_deref(), question.tip_id.as_deref());
    if !known.is_empty() {
        system = format!("{system}\n\n{known}");
    }
    let mut messages = vec![json!({"role": "system", "content": system})];
    messages.extend(last.into_iter().rev().map(|message| {
        let content = if message.role == "user" {
            let asked = cx.zone.to_datetime(message.created_at.0).strftime("%a %H:%M");
            format!("[{asked}] {}", message.content)
        } else {
            message.content
        };
        json!({"role": message.role, "content": content})
    }));
    messages.push(json!({"role": "user", "content": question.message}));
    Ok(messages)
}

fn request(settings: &Settings, messages: &[Value]) -> Value {
    json!({
        "model": settings.deepseek_model,
        "max_tokens": settings.mentor_max_tokens,
        "temperature": settings.mentor_temperature,
        "messages": messages,
        "thinking": {"type": "disabled"},
    })
}

/// One whole answer, without tools.
async fn whole(app: &App, settings: &Settings, messages: &[Value]) -> Result<String> {
    let said = ai::chat(app, settings, &request(settings, messages), WAITS).await.map_err(failed)?;
    if said.text.is_empty() {
        return Err(Error::new(502, "mentor_failed", "The mentor service answered with nothing"));
    }
    Ok(said.text)
}

async fn keep(cx: &Cx, conversation: Uuid, question: &str, answer: &str, parts: &[Value]) -> Result<()> {
    // The answer a microsecond later, so it always sorts after its question.
    const SQL: &str = "WITH said AS (
            INSERT INTO mentor_messages (id, user_id, role, content, created_at, conversation_id, parts)
            VALUES ($1, $3, 'user', $5, $7, $4, NULL),
                ($2, $3, 'assistant', $6, $7::timestamptz + interval '1 microsecond', $4, $8))
        UPDATE mentor_conversations SET updated_at = $7 WHERE id = $4";
    let parts = (!parts.is_empty()).then(|| Value::from(parts));
    let (asked, answered, now) = (Uuid::new_v4(), Uuid::new_v4(), At(cx.now));
    cx.db.run(SQL, &[&asked, &answered, &cx.user.id, &conversation, &question, &answer, &now, &parts]).await?;
    Ok(())
}

#[derive(Serialize)]
struct AnswerOut {
    reply: String,
    created_at: At,
    chats_remaining: usize,
}

/// The app before chats: its latest conversation goes on, without tools.
async fn answer(mut cx: Cx, Body(question): Body<Question>) -> Result<Json<AnswerOut>> {
    open_to(&cx)?;
    cx.count(&LIMIT, cx.settings.mentor_chats_per_day)?;
    let conversation = latest(&cx).await?;
    let reply = if is_demo(&cx.settings) {
        texts(cx.user.ui_language.as_deref()).mentor_demo_reply.to_owned()
    } else {
        let messages = conversation_so_far(&cx, &question, conversation.as_ref().map(|chat| chat.id)).await?;
        let (app, settings) = (cx.app.clone(), cx.settings.clone());
        cx.outside(whole(&app, &settings, &messages)).await?
    };
    let conversation = match conversation {
        Some(conversation) => conversation,
        None => begin(&cx, &question.message).await?,
    };
    keep(&cx, conversation.id, &question.message, &reply, &[]).await?;
    Ok(Json(AnswerOut { reply, created_at: At(cx.now), chats_remaining: left(&cx) }))
}

/// A question answered as it is written.
async fn stream(cx: Cx, Body(question): Body<Question>) -> Result<Response> {
    open_to(&cx)?;
    cx.count(&LIMIT, cx.settings.mentor_chats_per_day)?;
    // Before anything is sent: someone else's chat is a plain 404.
    let conversation = match question.conversation_id {
        Some(id) => mine(&cx, id).await?,
        None => match latest(&cx).await?.filter(|_| !question.new_conversation) {
            Some(latest) => latest,
            None => begin(&cx, &question.message).await?,
        },
    };
    let (send, mut receive) = mpsc::channel(64);
    let app = cx.app.clone();
    tokio::spawn(async move {
        app.later(async move {
            let screen = Screen { send, first: None, started: Instant::now() };
            let mut talk = Talk { cx, question, conversation, screen, parts: Vec::new(), used: Used::default() };
            if let Err(error) = talk.go().await {
                let said = if error.status == 500 { log::error } else { log::warn };
                said("mentor answer broke off", &[("code", (&*error.code).into()), ("detail", error.detail().into())]);
                talk.screen.break_off().await;
            }
        })
        .await;
    });
    let body = futures_util::stream::poll_fn(move |context| receive.poll_recv(context));
    let headers = [("content-type", "text/event-stream; charset=utf-8"), ("cache-control", "no-cache")];
    Ok((headers, Stream::from_stream(body)).into_response())
}

/// Where the events go. The learner may have left; the answer is finished all the same.
struct Screen {
    send: mpsc::Sender<std::io::Result<Bytes>>,
    started: Instant,
    /// How long the first visible piece took.
    first: Option<Duration>,
}

impl Screen {
    async fn event(&self, event: &Value) {
        let _ = self.send.send(Ok(Bytes::from(format!("data: {event}\n\n")))).await;
    }

    async fn show(&mut self, event: Value) {
        self.first.get_or_insert_with(|| self.started.elapsed());
        self.event(&event).await;
    }

    /// The stream ends as a broken connection does, which the app says in its own words.
    async fn break_off(&self) {
        let _ = self.send.send(Err(std::io::Error::other("the mentor stopped"))).await;
    }
}

/// Tokens of one answer over its rounds, and how much of the prompt the model's cache served.
#[derive(Default, Serialize)]
struct Used {
    prompt_tokens: i64,
    completion_tokens: i64,
    cached_tokens: i64,
    rounds: i64,
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    args: String,
}

struct Talk {
    cx: Cx,
    question: Question,
    conversation: Conversation,
    screen: Screen,
    /// The tool steps with their cards, kept with the answer.
    parts: Vec<Value>,
    used: Used,
}

impl Talk {
    async fn go(&mut self) -> Result<()> {
        let chat = self.conversation.id;
        self.screen.event(&json!({"conversation": {"id": chat, "title": self.conversation.title}})).await;
        let demo = is_demo(&self.cx.settings);
        let said = if demo { self.canned().await? } else { self.ask().await? };
        let said = if said.is_empty() { " " } else { &*said };
        keep(&self.cx, chat, &self.question.message, said, &self.parts).await?;
        self.measure(demo).await;
        let done =
            json!({"done": true, "created_at": At(self.cx.now).with_offset(), "chats_remaining": left(&self.cx)});
        self.screen.event(&done).await;
        self.summarise().await
    }

    async fn canned(&mut self) -> Result<String> {
        for (name, args) in demo::tools_for(&self.question.message) {
            let id = format!("demo-{}", self.parts.len());
            self.run(name, &args, &id).await?;
        }
        let reply = texts(self.cx.user.ui_language.as_deref()).mentor_demo_reply;
        let between = Duration::from_millis(self.cx.settings.mentor_demo_stream_delay_ms);
        for word in reply.split_inclusive(' ') {
            if !between.is_zero() {
                tokio::time::sleep(between).await;
            }
            self.screen.show(json!({"delta": word})).await;
        }
        Ok(reply.to_owned())
    }

    /// Asks the model, runs the tools it calls and tells it their results, until it answers.
    async fn ask(&mut self) -> Result<String> {
        if !has_key(&self.cx.settings) {
            return Err(failed(Failure::NoKey));
        }
        let mut messages = conversation_so_far(&self.cx, &self.question, Some(self.conversation.id)).await?;
        let mut answer = String::new();
        for round in 0..=MAX_TOOL_ROUNDS {
            let mut body = request(&self.cx.settings, &messages);
            body["stream"] = true.into();
            body["stream_options"] = json!({"include_usage": true});
            let with_tools = round < MAX_TOOL_ROUNDS;
            if with_tools {
                body["tools"] = serde_json::to_value(&*TOOLS).map_err(Error::internal)?;
            }
            // Nothing is held while the model writes.
            self.cx.db.let_go();
            let heard = self.listen(&body, round, with_tools).await;
            self.cx.db.take_again(&self.cx.app.pool).await?;
            let (said, calls) = heard?;
            answer += &said;
            if calls.is_empty() {
                break;
            }
            let shape = |call: &Call| {
                let args = if call.args.is_empty() { "{}" } else { &call.args };
                json!({"id": call.id, "type": "function", "function": {"name": call.name, "arguments": args}})
            };
            let tool_calls: Vec<Value> = calls.iter().map(shape).collect();
            let content = (!said.is_empty()).then_some(said);
            messages.push(json!({"role": "assistant", "content": content, "tool_calls": tool_calls}));
            for call in &calls {
                let args: Args = serde_json::from_str(&call.args).unwrap_or_default();
                let result = self.run(&call.name, &args, &call.id).await?;
                messages.push(json!({"role": "tool", "tool_call_id": call.id, "content": result.to_string()}));
            }
        }
        Ok(answer)
    }

    /// One round of the model's answer: its text, shown as it comes, and the tools it calls.
    async fn listen(&mut self, body: &Value, round: usize, with_tools: bool) -> Result<(String, Vec<Call>)> {
        let (app, settings) = (self.cx.app.clone(), self.cx.settings.clone());
        let mut answer = ai::send(&app, &settings, body, WAITS).await.map_err(failed)?;
        let (mut said, mut calls) = (String::new(), BTreeMap::<i64, Call>::new());
        let mut guard = markup::Guard::default();
        let mut unread = Vec::new();
        while let Some(piece) = answer.chunk().await.map_err(|_| failed(Failure::Unanswered))? {
            unread.extend_from_slice(&piece);
            // Whole lines only: a piece may end in the middle of one, or of a letter.
            let Some(end) = unread.iter().rposition(|byte| *byte == b'\n') else { continue };
            let lines: Vec<u8> = unread.drain(..=end).collect();
            for line in String::from_utf8_lossy(&lines).lines() {
                let Some(event) = line.strip_prefix("data:").and_then(|data| serde_json::from_str(data).ok()) else {
                    continue;
                };
                let shown = guard.feed(self.read(&event, &mut calls));
                if !shown.is_empty() {
                    said += &shown;
                    self.screen.show(json!({"delta": shown})).await;
                }
            }
        }
        let tail = guard.end();
        if !tail.is_empty() {
            said += &tail;
            self.screen.show(json!({"delta": tail})).await;
        }
        if !guard.held.is_empty() {
            let written = markup::calls(&guard.held);
            let names: Vec<&str> = written.iter().map(|(name, _)| name.as_str()).collect();
            log::warn(
                "mentor tool call written as text",
                &[("tools", names.join(" ").into()), ("run", with_tools.into())],
            );
            // Run as the calls they are; past the last round they are dropped, as any call then.
            if with_tools {
                let after = calls.keys().last().map_or(0, |last| last + 1);
                for (n, (name, args)) in (0..).zip(written) {
                    let id = format!("text-call-{round}-{n}");
                    calls.insert(after + n, Call { id, name, args: Value::Object(args).to_string() });
                }
            }
        }
        let named = |(n, call): (usize, Call)| {
            if call.id.is_empty() { Call { id: format!("call-{n}"), ..call } } else { call }
        };
        Ok((said, calls.into_values().enumerate().map(named).collect()))
    }

    /// One event of the model's stream: returns its text, adds up its tool calls and token use.
    fn read<'a>(&mut self, event: &'a Value, calls: &mut BTreeMap<i64, Call>) -> &'a str {
        let usage = &event["usage"];
        if usage.is_object() {
            let count = |value: &Value| value.as_i64().unwrap_or(0);
            let cached = count(&usage["prompt_cache_hit_tokens"]);
            self.used.cached_tokens +=
                if cached > 0 { cached } else { count(&usage["prompt_tokens_details"]["cached_tokens"]) };
            self.used.prompt_tokens += count(&usage["prompt_tokens"]);
            self.used.completion_tokens += count(&usage["completion_tokens"]);
            self.used.rounds += 1;
        }
        let delta = &event["choices"][0]["delta"];
        for piece in delta["tool_calls"].as_array().into_iter().flatten() {
            let call = calls.entry(piece["index"].as_i64().unwrap_or(0)).or_default();
            if let Some(id) = piece["id"].as_str() {
                call.id = id.to_owned();
            }
            call.name += piece["function"]["name"].as_str().unwrap_or_default();
            call.args += piece["function"]["arguments"].as_str().unwrap_or_default();
        }
        delta["content"].as_str().unwrap_or_default()
    }

    /// One tool step: shown as running, run, then shown done with its card.
    async fn run(&mut self, name: &str, args: &Args, id: &str) -> Result<Value> {
        self.screen.show(json!({"tool": {"id": id, "name": name, "status": "running"}})).await;
        let plan = self.question.plan.as_deref().unwrap_or_default();
        let outcome = tools::run(&self.cx, plan, name, args).await?;
        // The same activity twice in one answer shows once.
        let what = |card: &Value| ["kind", "deck_id", "article_id"].map(|key| card[key].clone());
        let again = |card: &Value| {
            let same = |part: &Value| part["card"]["type"] == "activity" && what(&part["card"]) == what(card);
            card["type"] == "activity" && self.parts.iter().any(same)
        };
        let card = outcome.card.filter(|card| !again(card));
        self.parts.push(json!({"type": "tool", "name": name, "card": card}));
        self.screen.show(json!({"tool": {"id": id, "name": name, "status": "done", "card": card}})).await;
        Ok(outcome.result)
    }

    /// Timing and token use (ADR 0078), for the weekly metrics. Losing it loses no answer.
    async fn measure(&self, demo: bool) {
        let took = self.screen.started.elapsed();
        let mut props = json!(self.used);
        if self.used.rounds == 0 {
            props = json!({});
        }
        props["first_ms"] = (self.screen.first.unwrap_or(took).as_millis() as u64).into();
        props["total_ms"] = (took.as_millis() as u64).into();
        props["tools"] = self.parts.iter().map(|part| part["name"].clone()).collect();
        props["demo"] = demo.into();
        log::info("mentor answer", &[("took", props.clone())]);
        if let Err(error) = record(&self.cx, "chat_message", &props).await {
            log::warn("mentor answer not recorded", &[("detail", error.detail().into())]);
        }
    }

    /// A chat long enough gets a line about what it was, which later chats read (ADR 0075).
    async fn summarise(&mut self) -> Result<()> {
        const PROMPT: &str = "Summarise this chat between an English learner and their study mentor in at most two short sentences, in English: what it was about and anything decided or promised. No greetings.";
        let chat = self.conversation.id;
        let Some(transcript) = memory::to_summarise(&self.cx.db, chat).await? else { return Ok(()) };
        let (app, settings) = (self.cx.app.clone(), self.cx.settings.clone());
        let summary = if settings.mentor_chat_demo || !has_key(&settings) {
            self.conversation.title.clone()
        } else {
            let messages =
                [json!({"role": "system", "content": PROMPT}), json!({"role": "user", "content": transcript})];
            match self.cx.outside(whole(&app, &settings, &messages)).await {
                Ok(summary) => summary,
                Err(_) => {
                    log::warn("mentor summary failed", &[]);
                    return Ok(());
                }
            }
        };
        memory::save_summary(&self.cx.db, chat, &summary).await
    }
}

#[cfg(test)]
mod tests {
    use super::title_of;

    #[test]
    fn a_chat_is_named_by_its_first_question_cut_at_a_word() {
        assert_eq!(title_of("  Hello\n there "), "Hello there");
        let title = title_of(&"word ".repeat(30));
        assert!(title.chars().count() <= 61 && title.ends_with("word…"), "{title}");
    }
}
