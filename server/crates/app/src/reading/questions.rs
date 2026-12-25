//! The questions after a text: with options and the right one's place, or open, with word limits.

use serde::{Deserialize, Serialize};
use slovar_core::reading::MOST_ANSWER_WORDS;
use slovar_kit::input::{Int, Text};
use slovar_kit::{Db, Error, Result, record};
use std::collections::HashSet;
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

/// Whose they are: a text's, or one giving's to a group (the giver's own copy).
#[derive(Clone, Copy)]
pub enum Of {
    Reading(Uuid),
    Giving(Uuid),
}

impl Of {
    /// The text, or the giving: one of the two.
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Reading(id) => (Some(id), None),
            Self::Giving(id) => (None, Some(id)),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct QuestionOut {
    pub id: String,
    pub kind: String,
    pub q: String,
    pub options: Option<Vec<String>>,
    pub answer: Option<i16>,
    pub min: Option<i16>,
    pub max: Option<i16>,
}

record! {
    pub struct Row {
        pub id: Uuid,
        pub assignment_id: Option<Uuid>,
        kind: String,
        text: String,
        /// Python kept «no options» as JSON's null.
        options: Option<Jsonb<Option<Vec<String>>>>,
        answer: Option<i16>,
        min_words: Option<i16>,
        max_words: Option<i16>,
    }
}

impl From<Row> for QuestionOut {
    fn from(row: Row) -> Self {
        Self {
            id: format!("question:{}", row.id),
            kind: row.kind,
            q: row.text,
            options: row.options.and_then(|options| options.0),
            answer: row.answer,
            min: row.min_words,
            max: row.max_words,
        }
    }
}

pub async fn all(db: &Db, of: Of) -> Result<Vec<QuestionOut>> {
    const SQL: &str = "SELECT id, assignment_id, kind, text, options, answer, min_words, max_words
        FROM reading_questions WHERE reading_id = $1 OR assignment_id = $2 ORDER BY position";
    let (reading, giving) = of.ids();
    Ok(db.all::<Row>(SQL, &[&reading, &giving]).await?.into_iter().map(QuestionOut::from).collect())
}

/// A question as its writer leaves it.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "Written")]
pub struct QuestionIn {
    /// One kept from before, by `question:<id>`: changed in place, its answers kept with it.
    id: Option<Uuid>,
    text: String,
    ask: Ask,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Choice { options: Vec<String>, answer: i16 },
    Open { min: i16, max: i16 },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Choice,
    Open,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    id: Option<Text<0, 80>>,
    kind: Kind,
    q: Text<1, 300>,
    options: Option<Vec<Text<1, 120>>>,
    answer: Option<i64>,
    min: Option<Int<1, 500>>,
    max: Option<Int<1, 500>>,
}

impl TryFrom<Written> for QuestionIn {
    type Error = &'static str;

    fn try_from(from: Written) -> std::result::Result<Self, &'static str> {
        let ask = match from.kind {
            Kind::Choice => {
                let options: Vec<String> = from.options.unwrap_or_default().into_iter().map(Text::into_inner).collect();
                if !(2..=4).contains(&options.len()) || !different(&options) {
                    return Err("2 to 4 different options");
                }
                let answer = from.answer.filter(|answer| (0..options.len() as i64).contains(answer));
                Ask::Choice { answer: answer.ok_or("the right option's place")? as i16, options }
            }
            Kind::Open => match (from.min, from.max) {
                (Some(min), Some(max)) if min <= max => Ask::Open { min: min.0 as i16, max: max.0 as i16 },
                _ => return Err("an open question has min and max"),
            },
        };
        let id = from.id.and_then(|id| Uuid::parse_str(id.strip_prefix("question:")?).ok());
        Ok(Self { id, text: from.q.into_inner(), ask })
    }
}

fn different(options: &[String]) -> bool {
    options.iter().collect::<HashSet<_>>().len() == options.len()
}

impl QuestionIn {
    /// One a model wrote, made sound; `None` when it can't be. The least words asked for are
    /// never above 20: answers that had to reach 30–40 were too much for learners.
    pub fn drafted(question: &str, options: Option<&[String]>, answer: Option<i64>, words: (i64, i64)) -> Option<Self> {
        const MOST_ASKED: i16 = 20;
        let cut = |text: &str, most: usize| text.trim().chars().take(most).collect::<String>();
        let text = cut(question, 300);
        if text.is_empty() {
            return None;
        }
        let ask = match options {
            Some(options) => {
                let options: Vec<String> = options.iter().map(|o| cut(o, 120)).filter(|o| !o.is_empty()).collect();
                let answer = answer.filter(|answer| (0..options.len() as i64).contains(answer))?;
                if !(3..=4).contains(&options.len()) || !different(&options) {
                    return None;
                }
                Ask::Choice { options, answer: answer as i16 }
            }
            None => {
                let max = words.1.clamp(1, MOST_ANSWER_WORDS.into()) as i16;
                Ask::Open { min: (words.0.clamp(1, 500) as i16).min(max).min(MOST_ASKED), max }
            }
        };
        Some(Self { id: None, text, ask })
    }

    pub fn is_choice(&self) -> bool {
        matches!(self.ask, Ask::Choice { .. })
    }
}

pub fn few(questions: &[QuestionIn]) -> Result<()> {
    if questions.len() > 10 {
        return Err(Error::invalid("invalid_request", "Invalid fields: questions"));
    }
    Ok(())
}

/// These questions and no others: one kept from before is changed in place, a new one is added,
/// one left out is gone. The caller has begun and commits.
pub async fn replace(db: &Db, of: Of, questions: &[QuestionIn]) -> Result<()> {
    let (reading, giving) = of.ids();
    const KNOWN: &str = "SELECT id FROM reading_questions WHERE reading_id = $1 OR assignment_id = $2";
    let mut known: HashSet<Uuid> = db.column(KNOWN, &[&reading, &giving]).await?.into_iter().collect();
    let ids: Vec<Uuid> =
        questions.iter().map(|q| q.id.filter(|id| known.remove(id)).unwrap_or_else(Uuid::new_v4)).collect();
    let gone: Vec<Uuid> = known.into_iter().collect();
    const SQL: &str = "WITH gone AS (DELETE FROM reading_questions WHERE id = ANY($3))
        INSERT INTO reading_questions AS q
            (id, reading_id, assignment_id, position, kind, text, options, answer, min_words, max_words)
        SELECT n.id, $1::uuid, $2::uuid, n.place - 1, CASE WHEN n.options IS NULL THEN 'open' ELSE 'choice' END,
            n.text, n.options, n.answer, n.min, n.max
        FROM unnest($4::uuid[], $5::text[], $6::jsonb[], $7::int2[], $8::int2[], $9::int2[])
            WITH ORDINALITY AS n (id, text, options, answer, min, max, place)
        ON CONFLICT (id) DO UPDATE SET position = excluded.position, kind = excluded.kind, text = excluded.text,
            options = excluded.options, answer = excluded.answer, min_words = excluded.min_words,
            max_words = excluded.max_words";
    let texts: Vec<&str> = questions.iter().map(|q| q.text.as_str()).collect();
    let choice = |q: &QuestionIn| match &q.ask {
        Ask::Choice { options, answer } => Some((options.clone(), *answer)),
        Ask::Open { .. } => None,
    };
    let open = |q: &QuestionIn| match q.ask {
        Ask::Open { min, max } => Some((min, max)),
        Ask::Choice { .. } => None,
    };
    let options: Vec<Option<Jsonb<Vec<String>>>> =
        questions.iter().map(|q| choice(q).map(|(options, _)| Jsonb(options))).collect();
    let answers: Vec<Option<i16>> = questions.iter().map(|q| choice(q).map(|(_, answer)| answer)).collect();
    let min: Vec<Option<i16>> = questions.iter().map(|q| open(q).map(|(min, _)| min)).collect();
    let max: Vec<Option<i16>> = questions.iter().map(|q| open(q).map(|(_, max)| max)).collect();
    db.run(SQL, &[&reading, &giving, &gone, &ids, &texts, &options, &answers, &min, &max]).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> bool {
        serde_json::from_str::<QuestionIn>(json).is_ok()
    }

    #[test]
    fn a_question_is_whole_or_refused() {
        assert!(read(r#"{"kind": "choice", "q": "Which?", "options": ["a", "b"], "answer": 1}"#));
        assert!(!read(r#"{"kind": "choice", "q": "Which?", "options": ["a", "a"], "answer": 1}"#));
        assert!(!read(r#"{"kind": "choice", "q": "Which?", "options": ["a", "b"], "answer": 2}"#));
        assert!(read(r#"{"kind": "open", "q": "Why?", "min": 5, "max": 5}"#));
        assert!(!read(r#"{"kind": "open", "q": "Why?", "min": 6, "max": 5}"#));
    }

    #[test]
    fn a_models_question_is_made_sound_or_dropped() {
        let four: Vec<String> = ["a", " b ", "c", "d"].map(String::from).to_vec();
        let kept = QuestionIn::drafted(" Which? ", Some(&four), Some(1), (15, 100)).map(|q| (q.text, q.ask));
        let options = ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(kept, Some(("Which?".into(), Ask::Choice { options, answer: 1 })));
        assert!(QuestionIn::drafted("Which?", Some(&four), Some(4), (15, 100)).is_none());
        assert!(QuestionIn::drafted("Which?", Some(&four[..2]), Some(0), (15, 100)).is_none());
        let open = QuestionIn::drafted("Why?", None, None, (40, 9000)).map(|q| q.ask);
        assert_eq!(open, Some(Ask::Open { min: 20, max: 500 }));
    }
}
