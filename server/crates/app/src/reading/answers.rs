//! Answers to the questions after a text: the latest answer to each open question, within its
//! word limits; and one answer to each question with options, which stays as given. One written
//! offline arrives later: an older edit after a newer one is kept out.

use crate::bank;
use axum::Json;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use slovar_core::cards::tokens;
use slovar_core::reading::MOST_ANSWER_WORDS;
use slovar_kit::input::{Int, Query, Text};
use slovar_kit::{At, Body, Cx, Db, Error, Result, record};
use std::collections::BTreeMap;
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

record! {
    /// A reader's answer, with the question as it was answered.
    #[derive(Clone, Serialize)]
    pub struct Answer {
        pub question_ref: String,
        question_text: String,
        text: String,
        words: i16,
        sent_at: At,
        updated_at: At,
        /// A question with options: the one picked, and whether it was right.
        choice: Option<i16>,
        pub correct: Option<bool>,
    }
}

#[derive(Deserialize)]
pub(super) struct Of {
    reading: String,
}

/// My answers to one text's questions (`library:<article>`, `reading:<id>`, `assignment:<id>`).
pub(super) async fn mine(cx: Cx, Query(of): Query<Of>) -> Result<Json<Vec<Answer>>> {
    const SQL: &str = "SELECT question_ref, question_text, text, words, sent_at, updated_at, choice, correct
        FROM reading_answers WHERE user_id = $1 AND reading_ref = $2 ORDER BY question_ref";
    cx.db.all(SQL, &[&cx.user.id, &of.reading]).await.map(Json)
}

/// How many questions of each text I have answered, for the library's rows.
pub(super) async fn counts(cx: Cx) -> Result<Json<BTreeMap<String, i64>>> {
    const SQL: &str = "SELECT reading_ref, count(*) FROM reading_answers WHERE user_id = $1 GROUP BY reading_ref";
    let rows = cx.db.rows(SQL, &[&cx.user.id]).await?;
    rows.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?))).collect::<Result<_>>().map(Json)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerIn {
    pub question_ref: Text<0, 80>,
    /// Limited in words once received; the characters only bound the request.
    #[serde(default)]
    pub text: Text<0, 10_000>,
    /// The option's place.
    pub choice: Option<Int<0, 9>>,
}

/// An answer sent straight away; a device with a store of its own uses its outbox.
pub(super) async fn give(cx: Cx, Body(body): Body<AnswerIn>) -> Result<StatusCode> {
    answer(&cx.db, cx.user.id, &body, At(cx.now)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The question an answer is for.
struct Asked {
    reading_ref: String,
    text: String,
    options: Vec<String>,
    right: Option<i16>,
    min: i16,
    max: i16,
}

record! {
    struct Row {
        reading_ref: String,
        text: String,
        options: Option<Jsonb<Option<Vec<String>>>>,
        answer: Option<i16>,
        min_words: Option<i16>,
        max_words: Option<i16>,
    }
}

/// If this reader may answer it: the library's, one of a text of their own, or one of a reading
/// given to a group of theirs.
async fn asked(db: &Db, user: Uuid, reference: &str) -> Result<Option<Asked>> {
    if let Some((reading_ref, question)) = bank::library_question(reference) {
        return Ok(Some(Asked {
            reading_ref,
            text: question.q.clone(),
            options: question.options.clone(),
            right: question.answer.map(|right| right as i16),
            min: question.min.unwrap_or(1),
            max: question.max.unwrap_or(1),
        }));
    }
    let Some(id) = reference.strip_prefix("question:").and_then(|id| Uuid::parse_str(id).ok()) else {
        return Ok(None);
    };
    const SQL: &str = "SELECT coalesce('assignment:' || q.assignment_id, 'reading:' || q.reading_id) AS reading_ref,
            q.text, q.options, q.answer, q.min_words, q.max_words
        FROM reading_questions q WHERE q.id = $1 AND CASE WHEN q.assignment_id IS NULL
            THEN EXISTS (SELECT 1 FROM readings r WHERE r.id = q.reading_id AND r.owner_id = $2)
            ELSE EXISTS (SELECT 1 FROM reading_assignments a JOIN group_members m ON m.group_id = a.group_id
                WHERE a.id = q.assignment_id AND a.removed_at IS NULL AND m.user_id = $2) END";
    Ok(db.first::<Row>(SQL, &[&id, &user]).await?.map(|row| Asked {
        reading_ref: row.reading_ref,
        text: row.text,
        options: row.options.and_then(|options| options.0).unwrap_or_default(),
        right: row.answer,
        min: row.min_words.unwrap_or(1),
        max: row.max_words.unwrap_or(1),
    }))
}

/// Saves a reader's answer.
pub async fn answer(db: &Db, user: Uuid, given: &AnswerIn, at: At) -> Result<()> {
    let asked = asked(db, user, &given.question_ref).await?;
    let asked = asked.ok_or_else(|| Error::missing("question_not_found", "No such question"))?;
    let choice = given.choice.map(|choice| choice.0 as i16);
    let is_choice = !asked.options.is_empty();
    let (text, words, correct) = if is_choice {
        let picked = choice.and_then(|choice| asked.options.get(choice as usize));
        let picked = picked.ok_or_else(|| Error::invalid("answer_no_choice", "Pick one of the options"))?;
        (picked.as_str(), 0, Some(choice == asked.right))
    } else {
        if choice.is_some() {
            return Err(Error::invalid("answer_no_choice", "This question has no options"));
        }
        let words = tokens(&given.text).len();
        if words > MOST_ANSWER_WORDS.min(asked.max) as usize {
            return Err(Error::invalid("answer_too_long", format!("At most {} words", asked.max)));
        }
        if words < asked.min as usize {
            return Err(Error::invalid("answer_too_short", format!("At least {} words", asked.min)));
        }
        (&*given.text, words as i16, None)
    };
    const SQL: &str = "INSERT INTO reading_answers AS a
            (id, user_id, question_ref, reading_ref, question_text, text, words, choice, correct, sent_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)
        ON CONFLICT (user_id, question_ref) DO UPDATE SET text = excluded.text, words = excluded.words,
            question_text = excluded.question_text, updated_at = excluded.updated_at
            WHERE excluded.choice IS NULL AND excluded.updated_at >= a.updated_at";
    let id = Uuid::new_v4();
    let reference = &*given.question_ref;
    let params: [slovar_kit::db::Param<'_>; 10] =
        [&id, &user, &reference, &asked.reading_ref, &asked.text, &text, &words, &choice, &correct, &at];
    if db.run(SQL, &params).await? == 0 && is_choice {
        return Err(Error::conflict("answer_final", "This question was answered already"));
    }
    Ok(())
}
