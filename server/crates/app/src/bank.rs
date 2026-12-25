//! What the app itself brings: Writing and Speaking questions and the reading library. Plain files
//! (`content/questions/`, `web/public/reading/`), part of the program, read once when first needed.
//! Ids are stable: a saved answer points at one, so never reuse or renumber one.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Deserialize, Serialize)]
pub struct WritingQuestion {
    pub id: String,
    pub topic: String,
    pub title: String,
    pub instruction: String,
    pub level: Option<String>,
    pub suggested_minutes: Option<i32>,
    /// IELTS Task 2 type: opinion, discussion, problem_solution, advantages, two_part (ADR 0081).
    pub task_type: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SpeakingQuestion {
    pub id: String,
    /// `spontaneous`, or `pronunciation` with the text to read out.
    pub exercise_type: String,
    pub text: String,
    pub topic: String,
    pub level: Option<String>,
    pub reference_text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Article {
    pub id: String,
    pub title: String,
    pub level: String,
    pub questions: Vec<ArticleQuestion>,
}

#[derive(Debug, Deserialize)]
pub struct ArticleQuestion {
    /// `library:<article>:<n>`: how an answer names it.
    pub id: String,
    pub q: String,
    #[serde(default)]
    pub options: Vec<String>,
    /// The right option's place.
    pub answer: Option<usize>,
    pub min: Option<i16>,
    pub max: Option<i16>,
}

fn read<T: DeserializeOwned>(name: &str, text: &str) -> T {
    // A test reads every file, so a wrong one never gets as far as a server.
    serde_json::from_str(text).unwrap_or_else(|error| unreachable!("{name}: {error}"))
}

pub static WRITING: LazyLock<Vec<WritingQuestion>> =
    LazyLock::new(|| read("writing", include_str!("../../../../content/questions/writing.json")));
pub static SPEAKING: LazyLock<Vec<SpeakingQuestion>> =
    LazyLock::new(|| read("speaking", include_str!("../../../../content/questions/speaking.json")));

static LIBRARY_FILES: include_dir::Dir<'_> =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/../../../web/public/reading");

/// The reading library's articles by their ref, `library:<id>`.
pub static LIBRARY: LazyLock<HashMap<String, Article>> = LazyLock::new(|| {
    let files = LIBRARY_FILES.files().filter(|file| !file.path().ends_with("index.json"));
    let articles = files.map(|file| read::<Article>("reading", file.contents_utf8().unwrap_or_default()));
    articles.map(|article| (format!("library:{}", article.id), article)).collect()
});

pub fn writing(id: &str) -> Option<&'static WritingQuestion> {
    WRITING.iter().find(|question| question.id == id)
}

pub fn speaking(id: &str) -> Option<&'static SpeakingQuestion> {
    SPEAKING.iter().find(|question| question.id == id)
}

/// A library question by its id, with its article's ref.
pub fn library_question(id: &str) -> Option<(String, &'static ArticleQuestion)> {
    let article_ref = id.rsplit_once(':')?.0;
    let question = LIBRARY.get(article_ref)?.questions.iter().find(|question| question.id == id)?;
    Some((article_ref.to_owned(), question))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_file_is_read_and_no_id_is_used_twice() {
        let writing: HashSet<_> = WRITING.iter().map(|question| &question.id).collect();
        let speaking: HashSet<_> = SPEAKING.iter().map(|question| &question.id).collect();
        assert_eq!((writing.len(), speaking.len()), (WRITING.len(), SPEAKING.len()));
        assert!(!LIBRARY.is_empty());
        for question in LIBRARY.values().flat_map(|article| &article.questions) {
            assert!(library_question(&question.id).is_some(), "{}", question.id);
            assert_eq!(question.options.is_empty(), question.answer.is_none(), "{}", question.id);
        }
    }
}
