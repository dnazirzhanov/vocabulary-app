//! What comes with the app, from `content/`: the course's decks, the glossary behind every word of
//! their examples, and the shadowing exercises. Part of the program, checked by a test, and
//! brought into the database when a version is released ([`load`]); loading again changes nothing.

use include_dir::{Dir, include_dir};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slovar_core::cards::tokens;
use slovar_kit::{App, Error, Result, log};
use std::collections::{BTreeMap, HashSet};

static FILES: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../../content");
const LEVELS: [&str; 3] = ["a1-a2", "b1-b2", "c1"];
/// The registry in web/src/illustrations/index.tsx.
const ILLUSTRATIONS: [&str; 5] = ["umbrella", "kettle", "lighthouse", "backpack", "key"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Deck {
    id: String,
    title: String,
    description: String,
    learning_language: String,
    explanation_language: String,
    status: Status,
    content_version: i32,
    #[serde(rename = "source")]
    _source: String,
    #[serde(rename = "review_status")]
    _review_status: Review,
    /// The course level («A1–A2»), and its place in the sequence of levels.
    level: Option<String>,
    #[serde(default)]
    level_order: i32,
    course_goal: Option<Goal>,
    words: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Draft,
    Published,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Review {
    Draft,
    Reviewed,
}

/// The promise shown to learners: every number needs a source, so a claim is never invented.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Goal {
    target_words: i32,
    coverage_percent: i32,
    source: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Word {
    id: String,
    headword: String,
    pos: Pos,
    translation: String,
    #[serde(default)]
    also_accept: Vec<String>,
    example: String,
    example_ru: String,
    illustration: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Pos {
    Noun,
    Verb,
    Adjective,
    Adverb,
}

/// The meaning of one form of a word, as it stands in an example.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Form {
    ru: String,
    lemma: Option<String>,
    note: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Exercise {
    slug: String,
    title: String,
    #[serde(default)]
    description: String,
    difficulty: String,
    duration_ms: i32,
    #[serde(default = "english")]
    language: String,
    speaker: Option<String>,
    audio_filename: String,
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    sentences: Vec<Sentence>,
}

fn english() -> String {
    "en".to_owned()
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sentence {
    start_ms: i32,
    end_ms: i32,
    text: String,
}

struct Content {
    decks: Vec<(Deck, Vec<Word>)>,
    glossary: BTreeMap<String, Form>,
    exercises: Vec<Exercise>,
}

fn read<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let text = FILES.get_file(path).and_then(|file| file.contents_utf8()).ok_or_else(|| format!("{path}: missing"))?;
    serde_saphyr::from_str(text).map_err(|error| format!("{path}: {error}"))
}

/// All of it, or every problem found, so that they can be mended in one go.
fn all() -> Result<Content, Vec<String>> {
    let level = |level: &&str| Ok((read(&format!("{level}/deck.yaml"))?, read(&format!("{level}/words.yaml"))?));
    let read_all = || {
        Ok::<_, String>(Content {
            decks: LEVELS.iter().map(level).collect::<Result<_, String>>()?,
            glossary: read("glossary.yaml")?,
            exercises: read("shadowing/exercises.yaml")?,
        })
    };
    let content = read_all().map_err(|problem| vec![problem])?;
    let problems = problems(&content);
    if problems.is_empty() { Ok(content) } else { Err(problems) }
}

fn problems(content: &Content) -> Vec<String> {
    let mut found = Vec::new();
    let mut check = |fine: bool, problem: String| {
        if !fine {
            found.push(problem);
        }
    };
    let sized = |text: &str, most: usize| !text.trim().is_empty() && text.chars().count() <= most;
    let is_slug = |id: &str| {
        let plain = |part: &str| {
            !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        };
        id.len() <= 64 && id.split('-').all(plain)
    };
    let mut taught = HashSet::new();
    for (deck, words) in &content.decks {
        let at = &deck.id;
        check(is_slug(at) && sized(&deck.title, 120) && sized(&deck.description, 2000), format!("{at}: its texts"));
        check(deck.learning_language == "en" && deck.explanation_language == "ru", format!("{at}: its languages"));
        check(deck.words.len() >= 4, format!("{at}: too few words"));
        if let Some(goal) = &deck.course_goal {
            check(sized(&goal.source, 300), format!("{at}: a goal needs its source"));
            let fine = (1..=10_000).contains(&goal.target_words) && (1..=100).contains(&goal.coverage_percent);
            check(fine, format!("{at}: the goal's numbers"));
        }
        let mut ids = HashSet::new();
        for word in words {
            let at = format!("{at}/{}", word.id);
            check(is_slug(&word.id), format!("{at}: not an id"));
            check(ids.insert(&word.id), format!("{at}: twice"));
            let fine = sized(&word.headword, 64) && sized(&word.translation, 120);
            check(fine && word.also_accept.iter().all(|also| sized(also, 64)), format!("{at}: its words"));
            check(sized(&word.example, 300) && sized(&word.example_ru, 300), format!("{at}: its example"));
            // The typing exercise takes the word out of the example, so it must be there as it is.
            let whole = has_word(&word.example, &word.headword);
            check(whole, format!("{at}: the example must have {:?} as a whole word", word.headword));
            let known = word.illustration.as_deref().is_none_or(|name| ILLUSTRATIONS.contains(&name));
            check(known, format!("{at}: no such illustration"));
            for form in forms(&word.example) {
                check(content.glossary.contains_key(&form), format!("glossary.yaml: no {form:?} ({at})"));
            }
        }
        for word in &deck.words {
            check(ids.contains(word), format!("{at}: unknown word {word:?}"));
            // Progress is kept by word, so it could only be met once anyway.
            check(taught.insert(word), format!("{at}: {word:?} is listed twice"));
        }
    }
    for (form, entry) in &content.glossary {
        let at = format!("glossary.yaml: {form:?}");
        check(forms(form) == [form.as_str()], format!("{at} must be one lowercase form"));
        check(sized(&entry.ru, 200), format!("{at}: its meaning"));
        let short = |text: &Option<String>, most| text.as_ref().is_none_or(|text| sized(text, most));
        check(short(&entry.lemma, 64) && short(&entry.note, 120), format!("{at}: its lemma or note"));
    }
    for exercise in &content.exercises {
        let at = format!("shadowing: {}", exercise.slug);
        check(is_slug(&exercise.slug) && sized(&exercise.title, 200), at.clone());
        check(audio(exercise).is_some(), format!("{at}: no audio"));
        let levels = ["beginner", "intermediate", "advanced"];
        check(levels.contains(&&*exercise.difficulty), format!("{at}: its difficulty"));
        check(exercise.sentences.iter().all(|s| s.start_ms < s.end_ms), format!("{at}: its sentences"));
    }
    found
}

fn has_word(text: &str, word: &str) -> bool {
    let (text, word) = (text.to_lowercase(), word.to_lowercase());
    let joins = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut places = text.match_indices(&word);
    places.any(|(at, _)| !joins(text[..at].chars().next_back()) && !joins(text[at + word.len()..].chars().next()))
}

fn audio(exercise: &Exercise) -> Option<&'static [u8]> {
    FILES.get_file(format!("shadowing/audio/{}", exercise.audio_filename)).map(|file| file.contents())
}

/// The words of an example as they are looked up.
fn forms(example: &str) -> Vec<String> {
    tokens(example).into_iter().map(str::to_lowercase).collect()
}

/// Brings the database up to these files. A learner's own decks and exercises are not touched.
pub async fn load(app: &App) -> Result<()> {
    let content = all().map_err(|problems| Error::internal(problems.join("\n")))?;
    const WORDS: &str = "INSERT INTO words (id, headword, pos, translation, also_accept, example,
            example_translation, illustration)
        SELECT id, headword, pos, translation, ARRAY(SELECT jsonb_array_elements_text(also_accept)), example,
            example_ru, illustration
        FROM jsonb_to_recordset($1) AS w (id text, headword text, pos text, translation text, also_accept jsonb,
            example text, example_ru text, illustration text)
        ON CONFLICT (id) DO UPDATE SET headword = excluded.headword, pos = excluded.pos,
            translation = excluded.translation, also_accept = excluded.also_accept, example = excluded.example,
            example_translation = excluded.example_translation, illustration = excluded.illustration";
    const DECK: &str = "INSERT INTO decks (id, title, description, learning_language, explanation_language, status,
            content_version, level, level_order, goal_words, goal_coverage_percent)
        SELECT * FROM jsonb_to_record($1) AS d (id text, title text, description text, learning_language text,
            explanation_language text, status text, content_version int, level text, level_order int,
            goal_words int, goal_coverage_percent int)
        ON CONFLICT (id) DO UPDATE SET title = excluded.title, description = excluded.description,
            learning_language = excluded.learning_language, explanation_language = excluded.explanation_language,
            status = excluded.status, content_version = excluded.content_version, level = excluded.level,
            level_order = excluded.level_order, goal_words = excluded.goal_words,
            goal_coverage_percent = excluded.goal_coverage_percent";
    const EMPTY: &str = "DELETE FROM deck_words WHERE deck_id = $1";
    const ORDER: &str = "INSERT INTO deck_words (deck_id, word_id, position)
        SELECT $1, word, place - 1 FROM unnest($2::text[]) WITH ORDINALITY AS o (word, place)";
    const GLOSSARY: &str = "WITH gone AS (DELETE FROM glossary WHERE NOT $1::jsonb ? form)
        INSERT INTO glossary (form, ru, lemma, note)
        SELECT key, value->>'ru', value->>'lemma', value->>'note' FROM jsonb_each($1::jsonb)
        ON CONFLICT (form) DO UPDATE SET ru = excluded.ru, lemma = excluded.lemma, note = excluded.note";
    const EXERCISES: &str = "WITH here AS (
            SELECT * FROM jsonb_to_recordset($1) AS e (slug text, title text, description text, difficulty text,
                duration_ms int, language text, transcript text, sentences json, speaker text, audio_filename text,
                place int)
        ), gone AS (
            UPDATE shadowing_exercises SET is_active = false
            WHERE created_by IS NULL AND slug NOT IN (SELECT slug FROM here)
        ) INSERT INTO shadowing_exercises (id, slug, title, description, difficulty, duration_ms, language,
            transcript, sentences, speaker, audio_path, audio_mime_type, display_order)
        SELECT gen_random_uuid(), slug, title, description, difficulty, duration_ms, language, transcript, sentences,
            speaker, 'exercises/' || audio_filename, 'audio/mpeg', place FROM here
        ON CONFLICT (slug) DO UPDATE SET title = excluded.title, description = excluded.description,
            difficulty = excluded.difficulty, duration_ms = excluded.duration_ms, transcript = excluded.transcript,
            sentences = excluded.sentences, speaker = excluded.speaker, audio_path = excluded.audio_path,
            audio_mime_type = excluded.audio_mime_type, display_order = excluded.display_order, is_active = true";

    let storage = app.storage()?;
    for exercise in &content.exercises {
        let sound = audio(exercise).unwrap_or_default();
        let path = format!("exercises/{}", exercise.audio_filename);
        storage.put(&path, bytes::Bytes::from_static(sound), "audio/mpeg").await?;
    }
    let db = app.db().await?;
    db.begin();
    for (deck, words) in &content.decks {
        let goal = deck.course_goal.as_ref();
        let values = json!({
            "id": deck.id, "title": deck.title, "description": deck.description, "status": deck.status,
            "learning_language": deck.learning_language, "explanation_language": deck.explanation_language,
            "content_version": deck.content_version, "level": deck.level, "level_order": deck.level_order,
            "goal_words": goal.map(|goal| goal.target_words),
            "goal_coverage_percent": goal.map(|goal| goal.coverage_percent),
        });
        db.run(WORDS, &[&json!(words)]).await?;
        db.run(DECK, &[&values]).await?;
        db.run(EMPTY, &[&deck.id]).await?;
        db.run(ORDER, &[&deck.id, &deck.words]).await?;
    }
    db.run(GLOSSARY, &[&json!(content.glossary)]).await?;
    let numbered = content.exercises.iter().enumerate().map(|(place, exercise)| {
        let mut exercise = json!(exercise);
        exercise["place"] = place.into();
        exercise
    });
    db.run(EXERCISES, &[&numbered.collect::<Value>()]).await?;
    db.commit().await?;
    let words: usize = content.decks.iter().map(|(_, words)| words.len()).sum();
    log::info("content loaded", &[("words", words.into()), ("exercises", content.exercises.len().into())]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_is_whole() {
        let content = all().unwrap_or_else(|problems| panic!("{}", problems.join("\n")));
        assert!(content.decks.iter().all(|(deck, _)| deck.words.len() == 100));
    }

    #[test]
    fn a_problem_is_found_and_named() {
        let mut content = all().unwrap();
        let twice = content.decks[0].0.words[0].clone();
        content.decks[1].0.words.push(twice);
        content.decks[0].1[0].example = "Something unglossable here.".into();
        content.decks[2].1[0].illustration = Some("giraffe".into());
        let found = problems(&content).join("\n");
        for part in ["listed twice", "unknown word", "as a whole word", "no \"unglossable\"", "no such illustration"] {
            assert!(found.contains(part), "{part} in {found}");
        }
    }
}
