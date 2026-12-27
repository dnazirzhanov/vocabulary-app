//! What each word of a text means there (ADR 0091, 0099). A model writes every form's meaning in
//! the reader's card language, in batches; a form it leaves out falls back to the course glossary
//! (Russian), else the reader says it has no meaning yet, never a blank.

use super::questions::{self, Of, QuestionIn};
use crate::decks::draft::{Level, Pos, Provider, in_language};
use crate::decks::drafting;
use crate::me::CardLanguage;
use crate::{ai, bank, locale, shadowing};
use axum::Json;
use axum::http::HeaderMap;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_json::value::RawValue;
use slovar_core::cards::valid_headword;
use slovar_core::reading::forms;
use slovar_kit::input::{Path, Text};
use slovar_kit::{App, At, Body as Sent, Cx, Db, Error, Result, Settings, log, record, together};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

/// Forms a model call: about 5,000 tokens of answer, well inside its limit.
const BATCH: usize = 150;
const QUESTIONS_PER_TEXT: usize = 5;

/// A form's meaning as the reader keeps it, the static articles' shape.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Meaning {
    /// Dictionary form.
    l: String,
    /// Part of speech; none for a name, which is never offered as a card.
    p: Option<String>,
    t: String,
    d: Option<String>,
}

pub type Glossary = BTreeMap<String, Meaning>;

#[derive(Deserialize)]
struct Gloss {
    lemma: String,
    pos: serde_json::Value,
    meaning: String,
    explanation: Option<String>,
}

impl Gloss {
    fn kept(self, form: &str) -> Meaning {
        let whole = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        // Anything the model makes up is «other».
        let known: Pos = serde_json::from_value(self.pos.clone()).unwrap_or(Pos::Other);
        Meaning {
            l: whole(&self.lemma).unwrap_or_else(|| form.to_owned()),
            p: (self.pos != "name").then(|| known.code().to_owned()),
            t: self.meaning.trim().to_owned(),
            d: self.explanation.as_deref().and_then(whole),
        }
    }
}

#[derive(Deserialize)]
struct Drafted {
    question: String,
    options: Option<Vec<String>>,
    answer: Option<i64>,
    #[serde(default = "fifteen")]
    min_words: i64,
    #[serde(default = "hundred")]
    max_words: i64,
}

fn fifteen() -> i64 {
    15
}

fn hundred() -> i64 {
    100
}

#[derive(Deserialize)]
struct Answer {
    level: Option<Level>,
    forms: HashMap<String, Gloss>,
    #[serde(default)]
    questions: Vec<Drafted>,
}

/// Writes meanings, now or after an answer.
pub struct Drafting {
    pub app: App,
    pub settings: Arc<Settings>,
    pub provider: Provider,
    pub now: Timestamp,
}

impl Drafting {
    async fn ask(&self, text: &str, forms: &[String], language: CardLanguage, questions: usize) -> Result<Answer> {
        if self.provider == Provider::Demo {
            return Ok(demo(forms, language, questions));
        }
        let mut system = in_language(include_str!("../decks/prompts/gloss.txt"), language);
        if questions > 0 {
            system += &include_str!("../decks/prompts/questions.txt").replace("{COUNT}", &questions.to_string());
        }
        let listed: Vec<String> = forms.iter().map(|form| format!("- {form}")).collect();
        let prompt = format!("<text>\n{text}\n</text>\n\n<forms>\n{}\n</forms>", listed.join("\n"));
        ai::json(&self.app, &self.settings, &system, &prompt).await
    }

    /// Every form's meaning, and the text's level and questions if they are wanted.
    async fn meanings(
        &self,
        body: &[String],
        language: CardLanguage,
        questions: usize,
    ) -> Result<(Glossary, Option<Level>, Vec<Drafted>)> {
        let (text, forms) = (body.join("\n\n"), forms(body));
        let mut found = Glossary::new();
        let (mut level, mut drafted) = (None, Vec::new());
        for (n, batch) in forms.chunks(BATCH).enumerate() {
            // The first call also drafts the questions: no call of their own.
            let answer = self.ask(&text, batch, language, if n == 0 { questions } else { 0 }).await?;
            level = level.or(answer.level);
            if drafted.is_empty() {
                drafted = answer.questions;
            }
            for (form, gloss) in answer.forms {
                let form = form.to_lowercase();
                if batch.contains(&form) && !gloss.meaning.trim().is_empty() {
                    let meaning = gloss.kept(&form);
                    found.insert(form, meaning);
                }
            }
        }
        Ok((found, level, drafted))
    }

    /// A saved text's meanings and questions. Any failure leaves it «failed»: the reader offers to
    /// try again, never hangs.
    pub async fn write(self, id: Uuid) {
        let failed = match self.write_all(id).await {
            Ok(()) => return,
            Err(error) => error,
        };
        log::warn("a text's meanings failed", &[("code", failed.code.into())]);
        const SQL: &str =
            "UPDATE readings SET status = 'failed', updated_at = $2 WHERE id = $1 AND status = 'drafting'";
        let marked = async { self.app.db().await?.run(SQL, &[&id, &At(self.now)]).await };
        if let Err(error) = marked.await {
            log::error("a text was left drafting", &[("detail", error.to_string().into())]);
        }
    }

    async fn write_all(&self, id: Uuid) -> Result<()> {
        const TEXT: &str = "SELECT body, language FROM readings WHERE id = $1 AND status = 'drafting'";
        let Some(text) = self.app.db().await?.first::<Body>(TEXT, &[&id]).await? else { return Ok(()) };
        let language = CardLanguage::of(Some(&text.language));
        let (mut glossary, level, drafted) = self.meanings(&text.body.0, language, QUESTIONS_PER_TEXT).await?;
        let db = self.app.db().await?;
        fill_in(&db, &forms(&text.body.0), &mut glossary, language).await?;
        db.begin();
        questions::replace(&db, Of::Reading(id), &sound(&drafted)).await?;
        const SQL: &str =
            "UPDATE readings SET glossary = $2, level = $3, status = 'ready', updated_at = $4 WHERE id = $1";
        let level = level.map(|level| json!(level)).and_then(|level| level.as_str().map(str::to_owned));
        db.run(SQL, &[&id, &Jsonb(&glossary), &level, &At(self.now)]).await?;
        db.commit().await
    }
}

record! {
    struct Body { body: Jsonb<Vec<String>>, language: String }
}

/// Three with options, then two open ones; anything the model wrote wrong is left out.
fn sound(drafted: &[Drafted]) -> Vec<QuestionIn> {
    let sound = drafted
        .iter()
        .filter_map(|q| QuestionIn::drafted(&q.question, q.options.as_deref(), q.answer, (q.min_words, q.max_words)));
    let (mut choice, mut open): (Vec<_>, Vec<_>) = sound.partition(QuestionIn::is_choice);
    choice.truncate(3);
    open.truncate(2);
    choice.into_iter().chain(open).collect()
}

/// A form the model left out: the course's own glossary, which is in Russian.
async fn fill_in(db: &Db, forms: &[String], glossary: &mut Glossary, language: CardLanguage) -> Result<()> {
    let missing: Vec<&String> = forms.iter().filter(|form| !glossary.contains_key(*form)).collect();
    if missing.is_empty() || language != CardLanguage::Ru {
        return Ok(());
    }
    for row in db.rows("SELECT form, lemma, ru FROM glossary WHERE form = ANY($1)", &[&missing]).await? {
        let form: String = row.try_get("form")?;
        let lemma = row.try_get::<_, Option<String>>("lemma")?.unwrap_or_else(|| form.clone());
        glossary.insert(form, Meaning { l: lemma, p: Some("other".into()), t: row.try_get("ru")?, d: None });
    }
    Ok(())
}

fn demo(forms: &[String], language: CardLanguage, questions: usize) -> Answer {
    let gloss = |form: &String| {
        let meaning = locale::demo_meaning(form, language);
        (form.clone(), Gloss { lemma: form.clone(), pos: json!("other"), meaning, explanation: None })
    };
    let first = forms.first().cloned().unwrap_or_default();
    let question = |n: usize| {
        let choice = n <= 3;
        Drafted {
            question: format!(
                "Demo question {n}: {}",
                if choice { "which word is in the text?" } else { "what do you think?" }
            ),
            options: choice.then(|| vec![first.clone(), "zebra".into(), "violin".into(), "glacier".into()]),
            answer: choice.then_some(0),
            min_words: if choice { 15 } else { 5 },
            max_words: 100,
        }
    };
    Answer {
        level: Some(Level::B1),
        forms: forms.iter().map(gloss).collect(),
        questions: (1..=questions).map(question).collect(),
    }
}

// --- the words of a text worth learning (ADR 0105) ---

/// One for about every fifteen words the text has, within these.
const FEWEST_CHOSEN: usize = 5;
const MOST_CHOSEN: usize = 20;
const MOST_WITHOUT: usize = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choosing {
    /// Not these: kept from the text already, or dropped again.
    #[serde(default)]
    without: Vec<Text<0, 64>>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Chosen {
    /// Dictionary forms, small letters, in the text's order.
    words: Vec<String>,
}

record! {
    struct Glossed {
        status: String, body: Jsonb<Vec<String>>, glossary: Jsonb<Box<RawValue>>, words: i32, level: Option<String>
    }
}

/// What may be chosen: the text's dictionary forms whose meanings are written. A name has no part
/// of speech, and is never a card.
fn offered(body: &[String], glossary: &Glossary, without: &HashSet<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let entries = forms(body).into_iter().filter_map(|form| glossary.get(&form).map(|entry| (form, entry)));
    let words = entries.filter(|(_, entry)| entry.p.as_deref().is_some_and(|pos| !pos.is_empty()));
    let words = words.map(|(form, entry)| if entry.l.is_empty() { form } else { entry.l.to_lowercase() });
    words
        .filter(|word| word.len() <= 64 && valid_headword(word) && !without.contains(word))
        .filter(|word| seen.insert(word.clone()))
        .collect()
}

/// The words of my text most worth learning. Only named here: the app keeps them as cards in the
/// text's deck, as it keeps a tapped word. What the model names that isn't offered is left out.
pub(super) async fn choose_words(
    mut cx: Cx,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Sent(body): Sent<Choosing>,
) -> Result<Json<Chosen>> {
    let provider = drafting::provider(&cx, &headers)?;
    if body.without.len() > MOST_WITHOUT {
        return Err(Error::invalid("invalid_request", "Invalid fields: without"));
    }
    const SQL: &str = "SELECT status, body, glossary, words, level FROM readings WHERE id = $1 AND owner_id = $2";
    let text = cx.db.first::<Glossed>(SQL, &[&id, &cx.user.id]).await?.ok_or_else(super::not_found)?;
    if text.status != "ready" {
        return Err(Error::conflict("reading_not_ready", "Its meanings are not ready yet"));
    }
    let glossary: Glossary = serde_json::from_str(text.glossary.0.get()).map_err(|e| Error::internal(e.to_string()))?;
    let without = body.without.iter().map(|word| word.trim().to_lowercase()).collect();
    let words = offered(&text.body.0, &glossary, &without);
    if words.is_empty() {
        return Ok(Json(Chosen { words }));
    }
    let count = usize::try_from(text.words).unwrap_or(0).div_ceil(15).clamp(FEWEST_CHOSEN, MOST_CHOSEN);
    let named = if provider == Provider::Demo {
        longest(&words, count)
    } else {
        let level = text.level.as_deref().unwrap_or("B1");
        let system = include_str!("../decks/prompts/choose.txt");
        let system = system.replace("{COUNT}", &count.to_string()).replace("{LEVEL}", level);
        let prompt =
            format!("<text>\n{}\n</text>\n\n<words>\n{}\n</words>", text.body.0.join("\n\n"), words.join("\n"));
        let (app, settings) = (cx.app.clone(), cx.settings.clone());
        let chosen: Chosen = cx.outside(ai::json(&app, &settings, &system, &prompt)).await?;
        chosen.words.iter().map(|word| word.trim().to_lowercase()).collect()
    };
    Ok(Json(Chosen { words: words.into_iter().filter(|word| named.contains(word)).take(count).collect() }))
}

/// No model in the demo: the longest words, which are rarely the everyday ones.
fn longest(words: &[String], count: usize) -> HashSet<String> {
    let mut words = words.to_vec();
    words.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    words.into_iter().take(count).collect()
}

// --- a question's own words ---

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Writing,
    Speaking,
    Shadowing,
}

impl Kind {
    fn code(self) -> &'static str {
        match self {
            Self::Writing => "writing",
            Self::Speaking => "speaking",
            Self::Shadowing => "shadowing",
        }
    }
}

/// A shadowing sentence, `<exercise id>.<index>`, if this learner may open it. One at a time: a
/// transcript may run ten minutes, too long to gloss in one wait.
async fn sentence(cx: &Cx, reference: &str) -> Option<String> {
    let (exercise, place) = reference.split_once('.')?;
    let exercise = shadowing::open(&cx.db, &cx.user, Uuid::parse_str(exercise).ok()?).await.ok()?;
    exercise.sentence(place.parse().ok()?)
}

#[derive(Serialize)]
pub struct Prompt {
    glossary: Glossary,
}

/// Each word of a Writing or Speaking question, or of a shadowing sentence, with its meaning in
/// the learner's card language. Written once and kept for everyone. Only what the app itself
/// holds: it is no translator for any text.
pub(super) async fn prompt(
    mut cx: Cx,
    headers: HeaderMap,
    Path((kind, id)): Path<(PathKind, String)>,
) -> Result<Json<Prompt>> {
    let kind = kind.0;
    let provider = drafting::provider_uncounted(&cx, &headers)?;
    let language = CardLanguage::of(cx.user.language.as_deref());
    const KEPT: &str =
        "SELECT text, glossary FROM prompt_glossaries WHERE kind = $1 AND question_id = $2 AND language = $3";
    let (code, lang) = (kind.code(), language.code());
    let (text, kept) = together!(
        async {
            Ok::<_, Error>(match kind {
                Kind::Shadowing => sentence(&cx, &id).await,
                Kind::Writing => bank::writing(&id).map(|question| question.title.clone()),
                Kind::Speaking => bank::speaking(&id).map(|question| match question.reference_text.as_deref() {
                    Some(reference) if !question.text.is_empty() => format!("{}\n\n{reference}", question.text),
                    reference => reference.unwrap_or(&question.text).to_owned(),
                }),
            })
        },
        cx.db.first::<Kept>(KEPT, &[&code, &id, &lang]),
    )?;
    let text = text.ok_or_else(|| Error::missing("question_not_found", "No such question"))?;
    if let Some(kept) = kept.filter(|kept| kept.text == text) {
        return Ok(Json(Prompt { glossary: kept.glossary.0 }));
    }
    let drafting = Drafting { app: cx.app.clone(), settings: cx.settings.clone(), provider, now: cx.now };
    let body = [text];
    let (mut glossary, _, _) = cx.outside(drafting.meanings(&body, language, 0)).await?;
    fill_in(&cx.db, &forms(&body), &mut glossary, language).await?;
    const KEEP: &str = "INSERT INTO prompt_glossaries (kind, question_id, language, text, glossary, created_at)
        VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (kind, question_id, language) DO UPDATE SET text = excluded.text,
            glossary = excluded.glossary, created_at = excluded.created_at";
    cx.db.run(KEEP, &[&code, &id, &lang, &body[0], &Jsonb(&glossary), &At(cx.now)]).await?;
    Ok(Json(Prompt { glossary }))
}

record! {
    struct Kept { text: String, glossary: Jsonb<Glossary> }
}

/// The kind, in a path.
#[derive(Deserialize)]
#[serde(transparent)]
pub(super) struct PathKind(Kind);
