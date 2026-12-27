//! Drafting cards with a model (ADR 0018, 0019). It reads the material and writes; plain code then
//! checks every card, and a doubtful one is flagged for the teacher, never dropped in silence.
//! Development and tests run without any service: the demo makes placeholder cards that say so.

use crate::ai;
use crate::locale::demo_meaning;
use crate::me::CardLanguage;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use slovar_core::cards::{sentences, tokens};
use slovar_kit::settings::Environment;
use slovar_kit::{App, Result, Settings};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub enum Level {
    A1,
    A2,
    #[default]
    B1,
    B2,
    C1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pos {
    Noun,
    Verb,
    Adjective,
    Adverb,
    Phrase,
    Other,
}

impl Pos {
    pub fn code(self) -> &'static str {
        match self {
            Self::Noun => "noun",
            Self::Verb => "verb",
            Self::Adjective => "adjective",
            Self::Adverb => "adverb",
            Self::Phrase => "phrase",
            Self::Other => "other",
        }
    }
}

/// A part of speech outside our list («preposition», «idiom») is «other», not a failed draft.
fn any_other<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Pos, D::Error> {
    let named = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(named).unwrap_or(Pos::Other))
}

/// One card as drafted; its shape says nothing about its quality.
#[derive(Clone, Debug, Deserialize)]
pub struct Card {
    pub headword: String,
    #[serde(deserialize_with = "any_other")]
    pub pos: Pos,
    pub translation: String,
    pub example: String,
    pub example_translation: String,
    pub source_sentence: String,
}

#[derive(Deserialize)]
struct Drafted {
    cards: Vec<Card>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    DeepSeek,
    /// Placeholder cards, made without any service.
    Demo,
}

impl Provider {
    pub fn of(settings: &Settings, demo_asked: bool) -> Result<Self> {
        // Browser tests share a developer's server, which may hold a real key: they ask for the
        // demo. Only with development sign-in, which can't run in production.
        if demo_asked && !settings.jwt {
            return Ok(Self::Demo);
        }
        match settings.generation_provider.as_str() {
            "demo" => Ok(Self::Demo),
            "auto" if ai::key(settings).is_err() && settings.environment != Environment::Production => Ok(Self::Demo),
            _ => ai::key(settings).map(|_| Self::DeepSeek),
        }
    }
}

/// Who drafts, for one request.
#[derive(Clone)]
pub struct Drafter {
    pub app: App,
    pub settings: Arc<Settings>,
    pub provider: Provider,
    pub language: CardLanguage,
    pub level: Level,
}

#[derive(Deserialize)]
struct Language {
    name: String,
    script: String,
    #[serde(flatten)]
    examples: HashMap<String, (String, String)>,
}

#[derive(Deserialize)]
struct Example {
    headword: String,
    pos: String,
    example: String,
    source_sentence: String,
}

static LANGUAGES: LazyLock<HashMap<String, Language>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("prompts/languages.json"))
        .unwrap_or_else(|error| unreachable!("prompts/languages.json: {error}"))
});
static EXAMPLES: LazyLock<HashMap<String, Example>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("prompts/cards.json"))
        .unwrap_or_else(|error| unreachable!("prompts/cards.json: {error}"))
});

/// A prompt in the card's language, with one card as an example in it: an example in Russian pulls
/// the answer to Russian.
fn prompt(template: &str, kind: &str, language: CardLanguage) -> String {
    let (own, card) = (&LANGUAGES[language.code()], &EXAMPLES[kind]);
    let (translation, example_translation) = &own.examples[kind];
    let example = json!({"headword": card.headword, "pos": card.pos, "translation": translation,
        "example": card.example, "example_translation": example_translation, "source_sentence": card.source_sentence});
    in_language(template, language).replace("{EXAMPLE}", &example.to_string())
}

pub fn in_language(template: &str, language: CardLanguage) -> String {
    let own = &LANGUAGES[language.code()];
    template.replace("{LANGUAGE}", &own.name).replace("{SCRIPT}", &own.script)
}

fn already(avoid: &[String]) -> String {
    if avoid.is_empty() { "nothing yet".into() } else { avoid.join(", ") }
}

impl Drafter {
    /// The words of a text worth learning.
    pub async fn read_text(&self, text: &str, count: usize, avoid: &[String]) -> Result<Vec<Card>> {
        if self.provider == Provider::Demo {
            return Ok(self.demo_from_text(text, count, avoid));
        }
        let ask = format!(
            "Learners' level: {:?}. Choose up to {count} words or phrases.\nAlready in the deck: {}.\n\n\
            <material>\n{text}\n</material>",
            self.level,
            already(avoid)
        );
        self.cards(include_str!("prompts/draft.txt"), "draft", &ask, count).await
    }

    /// A full card for each word the learner named.
    pub async fn fill_words(&self, words: &[String]) -> Result<Vec<Card>> {
        if self.provider == Provider::Demo {
            return Ok(words.iter().map(|word| self.demo_card(word)).collect());
        }
        let listed: Vec<String> = words.iter().map(|word| format!("- {word}")).collect();
        let ask = format!("Learners' level: {:?}.\n\n<words>\n{}\n</words>", self.level, listed.join("\n"));
        self.cards(include_str!("prompts/fill.txt"), "fill", &ask, words.len()).await
    }

    /// The words a learner needs to talk about a topic.
    pub async fn on_topic(&self, topic: &str, count: usize, avoid: &[String]) -> Result<Vec<Card>> {
        if self.provider == Provider::Demo {
            let words = DEMO_TOPIC.iter().filter(|word| !avoid.iter().any(|known| known == *word));
            return Ok(words.take(count).map(|word| self.demo_card(word)).collect());
        }
        let ask = format!(
            "Learners' level: {:?}. Choose {count} words or phrases.\nAlready in the deck: {}.\n\n\
            <topic>\n{topic}\n</topic>",
            self.level,
            already(avoid)
        );
        self.cards(include_str!("prompts/topic.txt"), "topic", &ask, count).await
    }

    async fn cards(&self, template: &str, kind: &str, ask: &str, most: usize) -> Result<Vec<Card>> {
        let system = prompt(template, kind, self.language);
        let mut cards = ai::json::<Drafted>(&self.app, &self.settings, &system, ask).await?.cards;
        cards.truncate(most);
        Ok(cards)
    }

    fn demo_from_text(&self, text: &str, count: usize, avoid: &[String]) -> Vec<Card> {
        let mut taken: HashSet<String> = avoid.iter().cloned().collect();
        let mut cards = Vec::new();
        for sentence in sentences(text) {
            // Long lowercase words: likely content words, never names.
            for word in tokens(&sentence) {
                let long = word.chars().count() >= 6 && !word.contains('\'') && word == word.to_lowercase();
                if cards.len() < count && long && taken.insert(word.to_owned()) {
                    let mut card = self.demo_card(word);
                    (card.example, card.source_sentence) = (sentence.clone(), sentence.clone());
                    cards.push(card);
                }
            }
        }
        cards
    }

    fn demo_card(&self, word: &str) -> Card {
        let lower = word.to_lowercase();
        Card {
            headword: slovar_core::names::squash(&lower),
            pos: Pos::Other,
            translation: demo_meaning(&lower, self.language),
            example: format!("Here is {lower} in an example."),
            example_translation: String::new(),
            source_sentence: String::new(),
        }
    }
}

const DEMO_TOPIC: [&str; 20] = [
    "ticket",
    "journey",
    "station",
    "luggage",
    "passport",
    "departure",
    "arrival",
    "delay",
    "platform",
    "schedule",
    "check in",
    "boarding pass",
    "window seat",
    "customs",
    "souvenir",
    "guide",
    "map",
    "reservation",
    "receipt",
    "change",
];
