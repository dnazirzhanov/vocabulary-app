//! Writing (ADR 0068, 0081): IELTS Task 2 questions, an answer sent for feedback, and the archive
//! of every essay. The answer is saved before the model is asked, so it survives whatever happens.

mod evaluate;

use crate::bank::{self, WritingQuestion};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use slovar_kit::input::{Int, Path, Query, Text};
use slovar_kit::limits::{DAY, Limit};
use slovar_kit::{App, At, Body, Cx, Error, Result, record};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/writing/topics", get(topics))
        .route("/api/writing/questions", get(questions))
        .route("/api/writing/submissions", post(submit).get(archive))
        .route("/api/writing/submissions/{id}", get(show))
}

/// Every submission is one paid model call.
const SUBMISSIONS: Limit = Limit {
    name: "writing-submissions",
    window: DAY,
    code: "writing_limit",
    message: "Too many writing submissions today; try again tomorrow",
};
const EXCERPT: usize = 140;

#[derive(Serialize)]
struct Topic {
    topic: &'static str,
    question_count: usize,
}

/// Topics in the bank's order, each with its number of questions.
async fn topics(_: Cx) -> Json<Vec<Topic>> {
    let mut topics: Vec<Topic> = Vec::new();
    for question in bank::WRITING.iter() {
        match topics.iter_mut().find(|topic| topic.topic == question.topic) {
            Some(topic) => topic.question_count += 1,
            None => topics.push(Topic { topic: &question.topic, question_count: 1 }),
        }
    }
    Json(topics)
}

#[derive(Deserialize)]
struct Asked {
    topic: Option<String>,
}

async fn questions(_: Cx, Query(asked): Query<Asked>) -> Result<Json<Vec<&'static WritingQuestion>>> {
    let wanted = |question: &&WritingQuestion| asked.topic.as_ref().is_none_or(|topic| *topic == question.topic);
    let found: Vec<_> = bank::WRITING.iter().filter(wanted).collect();
    if found.is_empty() {
        return Err(Error::missing("unknown_topic", "That topic does not exist"));
    }
    Ok(Json(found))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Ru,
    Uz,
    Kk,
    Ky,
    Tg,
}

impl Language {
    fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
            Self::Uz => "uz",
            Self::Kk => "kk",
            Self::Ky => "ky",
            Self::Tg => "tg",
        }
    }

    /// As the model is told it.
    fn name(self) -> &'static str {
        match self {
            Self::En => "simple English",
            Self::Ru => "Russian",
            Self::Uz => "Uzbek",
            Self::Kk => "Kazakh",
            Self::Ky => "Kyrgyz",
            Self::Tg => "Tajik",
        }
    }
}

#[derive(Deserialize)]
struct Submitted {
    /// Made by the browser once an attempt; a retry of the same attempt carries the same id.
    client_id: Uuid,
    question_id: Text<1, 64>,
    answer: Text<1, 1_000_000>,
    #[serde(default)]
    time_spent_seconds: Option<Int<0, 86_400>>,
    #[serde(default = "english")]
    feedback_language: Language,
}

fn english() -> Language {
    Language::En
}

record! {
    #[derive(Serialize)]
    struct Submission {
        id: Uuid,
        question_id: String,
        answer: String,
        time_spent_seconds: Option<i32>,
        status: String,
        failure_code: Option<String>,
        evaluation: Option<Value>,
        created_at: At,
    }
}

macro_rules! columns {
    () => {
        "id, question_id, answer, time_spent_seconds, status, failure_code, evaluation, created_at"
    };
}

#[derive(Serialize)]
struct SubmissionOut {
    /// The whole question, so the screens can offer «write it again» without another request.
    question: Option<&'static WritingQuestion>,
    #[serde(flatten)]
    row: Submission,
}

impl From<Submission> for SubmissionOut {
    fn from(mut row: Submission) -> Self {
        if let Some(Value::Object(fields)) = &mut row.evaluation {
            // Marked before IELTS (ADR 0081): the general rubric, which didn't name itself.
            fields.entry("rubric").or_insert_with(|| "general".into());
        }
        Self { question: bank::writing(&row.question_id), row }
    }
}

async fn show(cx: Cx, Path(id): Path<Uuid>) -> Result<Json<SubmissionOut>> {
    const SQL: &str = concat!("SELECT ", columns!(), " FROM writing_submissions WHERE id = $1 AND user_id = $2");
    // Someone else's looks exactly like one that does not exist.
    let missing = || Error::missing("not_found", "Submission not found");
    let row: Submission = cx.db.first(SQL, &[&id, &cx.user.id]).await?.ok_or_else(missing)?;
    Ok(Json(row.into()))
}

async fn submit(mut cx: Cx, Body(body): Body<Submitted>) -> Result<Json<SubmissionOut>> {
    cx.count(&SUBMISSIONS, cx.settings.writing_submissions_per_day)?;
    let missing = || Error::missing("unknown_question", "That question does not exist");
    let question = bank::writing(&body.question_id).ok_or_else(missing)?;
    if body.answer.chars().count() > cx.settings.writing_max_answer_chars {
        return Err(Error::new(400, "answer_too_long", "The answer is too long"));
    }
    // A failed attempt is tried again, its text maybe edited meanwhile; so is one abandoned three
    // minutes ago (the server restarted while the model was thinking). Any other stays as it is.
    const TAKE: &str = "INSERT INTO writing_submissions AS w
            (id, user_id, client_id, question_id, answer, time_spent_seconds, feedback_language, status, created_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', $8)
        ON CONFLICT (user_id, client_id) DO UPDATE SET answer = excluded.answer,
            time_spent_seconds = excluded.time_spent_seconds, feedback_language = excluded.feedback_language,
            status = 'pending', failure_code = NULL, created_at = excluded.created_at
        WHERE w.question_id = excluded.question_id AND (w.status = 'failed'
            OR (w.status = 'pending' AND w.created_at <= excluded.created_at - interval '3 minutes'))
        RETURNING id";
    let (me, now) = (cx.user.id, At(cx.now));
    let seconds = body.time_spent_seconds.map(|seconds| seconds.0 as i32);
    let language = body.feedback_language;
    let params: [slovar_kit::db::Param<'_>; 8] =
        [&Uuid::new_v4(), &me, &body.client_id, &question.id, &&*body.answer, &seconds, &language.code(), &now];
    let Some(row) = cx.db.opt(TAKE, &params).await? else { return already(&cx, &body).await };
    let id: Uuid = row.try_get(0)?;

    let (app, settings) = (cx.app.clone(), cx.settings.clone());
    let evaluation = cx.outside(async { Ok(evaluate::ask(&app, &settings, question, &body.answer, language).await) });
    match evaluation.await? {
        Ok(evaluation) => {
            const DONE: &str = concat!(
                "UPDATE writing_submissions SET status = 'done', failure_code = NULL, evaluation = $2, model = $3,
                    evaluated_at = $4 WHERE id = $1 RETURNING ",
                columns!()
            );
            let evaluation = serde_json::to_value(evaluation)?;
            let done = cx.db.first::<Submission>(DONE, &[&id, &evaluation, &cx.settings.deepseek_model, &now]).await?;
            Ok(Json(done.ok_or_else(|| Error::missing("not_found", "Submission not found"))?.into()))
        }
        Err(error) => {
            const FAILED: &str = "UPDATE writing_submissions SET status = 'failed', failure_code = $2 WHERE id = $1";
            cx.db.run(FAILED, &[&id, &&*error.code]).await?;
            Err(error)
        }
    }
}

/// This attempt was here before: a double tap or a request sent again.
async fn already(cx: &Cx, body: &Submitted) -> Result<Json<SubmissionOut>> {
    const SQL: &str = concat!("SELECT ", columns!(), " FROM writing_submissions WHERE user_id = $1 AND client_id = $2");
    let row = cx.db.first::<Submission>(SQL, &[&cx.user.id, &body.client_id]).await?;
    match row {
        Some(row) if row.question_id != *body.question_id => {
            Err(Error::conflict("conflict", "This attempt belongs to another question"))
        }
        Some(row) if row.status == "done" => Ok(Json(row.into())),
        _ => Err(Error::conflict("writing_in_progress", "This answer is already being checked")),
    }
}

#[derive(Deserialize)]
struct Which {
    question_id: Option<String>,
}

#[derive(Serialize)]
struct Summary {
    id: Uuid,
    question_title: String,
    /// So the archive can group essays as the home groups questions.
    question_topic: &'static str,
    question_id: String,
    status: String,
    overall: Option<i32>,
    cefr_level: Option<String>,
    /// The IELTS overall band; `None` for answers marked on the general rubric.
    band: Option<f64>,
    word_count: i32,
    excerpt: String,
    created_at: At,
}

/// Every essay the learner wrote, newest first, with enough of each to recognise it.
async fn archive(cx: Cx, Query(which): Query<Which>) -> Result<Json<Vec<Summary>>> {
    // Counted and cut there: 500 whole essays are megabytes.
    const SQL: &str = "SELECT id, question_id, status, created_at, left(answer, 600) AS beginning,
            cardinality(regexp_split_to_array(answer, '\\s+')) AS words, (evaluation->>'overall')::int AS overall,
            evaluation->>'cefr_level' AS cefr_level, (evaluation->>'band')::float8 AS band
        FROM writing_submissions WHERE user_id = $1 AND ($2::text IS NULL OR question_id = $2)
        ORDER BY created_at DESC LIMIT 500";
    let rows = cx.db.rows(SQL, &[&cx.user.id, &which.question_id]).await?;
    let summary = |row: &slovar_kit::db::Row| {
        let question_id: String = row.try_get("question_id")?;
        let question = bank::writing(&question_id);
        Ok(Summary {
            id: row.try_get("id")?,
            question_title: question.map_or_else(|| question_id.clone(), |question| question.title.clone()),
            question_topic: question.map_or("", |question| &question.topic),
            question_id,
            status: row.try_get("status")?,
            overall: row.try_get("overall")?,
            cefr_level: row.try_get("cefr_level")?,
            band: row.try_get("band")?,
            word_count: row.try_get("words")?,
            excerpt: excerpt(row.try_get("beginning")?),
            created_at: row.try_get("created_at")?,
        })
    };
    Ok(Json(rows.iter().map(summary).collect::<Result<_>>()?))
}

/// The essay's opening on one line, cut at a word and marked when cut.
fn excerpt(answer: &str) -> String {
    let flat = answer.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = flat.char_indices().nth(EXCERPT) else { return flat };
    let cut = &flat[..end];
    let cut = cut.rsplit_once(' ').map_or(cut, |(whole, _)| whole);
    format!("{}…", cut.trim_end_matches([' ', ',', ';', ':', '.']))
}

#[cfg(test)]
mod tests {
    use super::excerpt;

    #[test]
    fn a_long_opening_is_cut_at_a_word() {
        assert_eq!(excerpt("One  two\nthree."), "One two three.");
        let long = "Reading, ".repeat(30);
        let cut = excerpt(&long);
        assert!(cut.ends_with("Reading…") && cut.chars().count() <= 141, "{cut}");
    }
}
