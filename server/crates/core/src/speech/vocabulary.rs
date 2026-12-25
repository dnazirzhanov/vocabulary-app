//! Which levels an answer's words come from, and how varied they are: the same answer always gets
//! the same score, and every number can be explained.
//!
//! - **Levels.** Each content word is looked up in the CEFR-J Wordlist (A1–B2) and the Octanove
//!   profile (C1–C2); see tools/english/ATTRIBUTION.md. A word in neither (a number, a word
//!   misheard) is *off-list*: reported, never counted as advanced.
//! - **Variety.** The share of different words in a moving window of 25, which unlike a plain share
//!   doesn't fall just because an answer is longer.
//! - **Repetition.** Content words said three times or more.

use super::english::{self, Content, Part};
use super::round;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const LEVELS: [&str; 6] = ["A1", "A2", "B1", "B2", "C1", "C2"];
/// Fewer content words say little about anyone's vocabulary.
const MIN_CONTENT_WORDS: usize = 20;
const WINDOW: usize = 25;
/// Set for *speech*, which uses far fewer rare words than writing: full marks for range at a
/// weighted share of 25 % above A2 (B1 counts 0.6, B2 1.0, C1+ 1.4), and for variety at 0.90. A
/// first calibration, not validated by examiners; tests pin its ordering.
const RANGE_FULL: f64 = 0.25;
const VARIETY: (f64, f64) = (0.40, 0.90);
const WEIGHTS: (f64, f64) = (0.6, 0.4);

#[derive(Debug, Serialize)]
pub struct Profile {
    #[serde(rename = "A1-A2")]
    pub basic: f64,
    #[serde(rename = "B1")]
    pub b1: f64,
    #[serde(rename = "B2")]
    pub b2: f64,
    #[serde(rename = "C1+")]
    pub advanced: f64,
}

#[derive(Debug, Serialize)]
pub struct Vocabulary {
    /// None when there is too little to judge.
    #[serde(skip)]
    pub score: Option<f64>,
    pub content_words: usize,
    pub unique_lemmas: usize,
    pub cefr_distribution: BTreeMap<&'static str, usize>,
    pub profile: Profile,
    pub mattr: f64,
    pub repeated: Vec<String>,
    pub advanced_words: Vec<String>,
    pub off_list: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<&'static str>,
}

/// The place in `LEVELS` of a word as this part of speech, or as any.
fn listed(word: &str, part: Option<Part>) -> Option<usize> {
    let levels = english::known(word)?.1;
    let of = |kind: char| {
        let digit = levels[levels.find(kind)? + 1..].chars().next()?;
        digit.to_digit(10).map(|level| level as usize - 1)
    };
    part.and_then(|part| of(part.letter())).or_else(|| of('*'))
}

/// A word's level: as this part of speech, then as any, then by its base («biased» is listed as
/// «bias», «carefully» as «careful»).
fn level(word: &Content<'_>) -> Option<usize> {
    let said = word.text.to_lowercase();
    let base = |word: &str| bases(word).iter().find_map(|base| listed(base, None));
    listed(&word.lemma, Some(word.part)).or_else(|| base(&word.lemma)).or_else(|| base(&said))
}

/// What a derived word may come from, most likely first.
fn bases(word: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (suffix, adds) in [("ly", &[""][..]), ("ed", &["", "e"]), ("ing", &["", "e"]), ("er", &[""]), ("est", &[""])] {
        let Some(stem) = word.strip_suffix(suffix).filter(|stem| stem.len() > 2) else { continue };
        found.extend(adds.iter().map(|add| format!("{stem}{add}")));
        let bytes = stem.as_bytes();
        if bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
            found.push(stem[..stem.len() - 1].to_owned()); // «stopped» → «stop»
        }
        if let Some(stem) = stem.strip_suffix('i') {
            found.push(format!("{stem}y")); // «happily» → «happy»
        }
    }
    found
}

/// The mean, over every window, of its share of different words.
fn variety(words: &[&str], window: usize) -> f64 {
    let different = |words: &[&str]| words.iter().collect::<BTreeSet<_>>().len() as f64;
    if words.len() <= window {
        return different(words) / words.len().max(1) as f64;
    }
    let shares = words.windows(window).map(|part| different(part) / window as f64);
    shares.sum::<f64>() / (words.len() - window + 1) as f64
}

pub fn of(transcript: &str) -> Vocabulary {
    let words = english::content(transcript);
    let lemmas: Vec<&str> = words.iter().map(|word| word.lemma.as_str()).collect();
    let levels: Vec<Option<usize>> = words.iter().map(level).collect();

    let mut counts = [0_usize; 6];
    levels.iter().flatten().for_each(|level| counts[*level] += 1);
    let on_list: usize = counts.iter().sum();
    let share = |of: std::ops::Range<usize>| counts[of].iter().sum::<usize>() as f64 / on_list.max(1) as f64;
    let (basic, b1, b2, advanced) = (share(0..2), share(2..3), share(3..4), share(4..6));
    let mattr = variety(&lemmas, WINDOW);

    // How often each is said, the first said first.
    let mut said: Vec<(&str, usize)> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    for lemma in &lemmas {
        let place = *places.entry(lemma).or_insert_with(|| {
            said.push((lemma, 0));
            said.len() - 1
        });
        said[place].1 += 1;
    }
    let unique_lemmas = said.len();
    said.sort_by_key(|(_, times)| std::cmp::Reverse(*times));
    let repeated = said.iter().take_while(|(_, times)| *times >= 3).take(5).map(|(word, _)| (*word).to_owned());

    let with_levels = || words.iter().zip(&levels);
    let high: BTreeSet<String> =
        with_levels().filter(|(_, level)| level.is_some_and(|l| l >= 3)).map(|(w, _)| w.text.to_lowercase()).collect();
    let off: BTreeSet<&str> = with_levels().filter(|(_, level)| level.is_none()).map(|(w, _)| w.text).collect();

    let enough = lemmas.len() >= MIN_CONTENT_WORDS && on_list > 0;
    let score = enough.then(|| {
        let range = ((b1 * 0.6 + b2 + advanced * 1.4) / RANGE_FULL).min(1.0);
        let varied = ((mattr - VARIETY.0) / (VARIETY.1 - VARIETY.0)).clamp(0.0, 1.0);
        round(100.0 * (WEIGHTS.0 * range + WEIGHTS.1 * varied), 1)
    });
    Vocabulary {
        score,
        content_words: lemmas.len(),
        unique_lemmas,
        cefr_distribution: LEVELS.into_iter().zip(counts).filter(|(_, count)| *count > 0).collect(),
        profile: Profile { basic: round(basic, 3), b1: round(b1, 3), b2: round(b2, 3), advanced: round(advanced, 3) },
        mattr: round(mattr, 3),
        repeated: repeated.collect(),
        advanced_words: high.into_iter().take(8).collect(),
        off_list: off.into_iter().take(10).map(str::to_owned).collect(),
        skipped: (!enough).then_some("insufficient_evidence"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPETITIVE_A1: &str = "I like my city. My city is good. It is very good. I like the food. The food is good. \
        I have friends. My friends are good. We go to the park. The park is nice. I like the park. My house is big. \
        My house is nice. I like my house. My family is good. I like my family very much.";
    const FLUENT_B2: &str = "If I were to describe my hometown, I'd say that it is easily one of the best places in the \
        world. Well, obviously I'm biased because I was born there and I love my country, my home city. Because I've \
        got lots of relatives, friends, and my beloved people living in there. Therefore, I appreciate it. So, if I \
        were to describe my typical morning routine, I'd say that I try to wake up as early as possible, sometimes as \
        early as 4am, however, I don't succeed in that very often, I have to admit. After waking up, before having \
        breakfast, I like to warm my body up by doing my physical exercise.";

    #[test]
    fn words_are_levelled_by_the_lists() {
        assert_eq!(listed("house", Some(Part::Noun)), Some(0));
        assert_eq!(listed("abandon", Some(Part::Verb)), Some(2));
        assert_eq!(listed("timid", Some(Part::Adjective)), Some(4));
        let carefully = Content { text: "carefully", lemma: "carefully".into(), part: Part::Adverb };
        assert!(level(&carefully).is_some());
    }

    #[test]
    fn unknown_words_are_off_the_list_not_advanced() {
        let named = of(&format!("{FLUENT_B2} Then Aibek drove to Bishkek with Zyxlotan."));
        assert!(!named.off_list.iter().any(|word| word == "Zyxlotan"));
        let misheard = of(&format!("{FLUENT_B2} The zyxlotan was quite flimbering."));
        assert!(misheard.off_list.iter().any(|word| word == "zyxlotan"), "{:?}", misheard.off_list);
        for found in [of(FLUENT_B2), named, misheard] {
            assert_eq!(found.profile.advanced, 0.0);
        }
    }

    #[test]
    fn variety_matches_values_worked_out_by_hand() {
        assert_eq!(variety(&["a", "b", "c", "a", "b"], 25), 0.6);
        assert_eq!(variety(&["a", "b", "c", "a", "b"], 3), 1.0);
        assert_eq!(variety(&["a", "a", "b", "b"], 2), 2.0 / 3.0);
        assert_eq!(variety(&[], 25), 0.0);
    }

    #[test]
    fn a_richer_answer_scores_higher_and_repetition_is_named() {
        let (poor, rich) = (of(REPETITIVE_A1), of(FLUENT_B2));
        assert!(poor.score.unwrap() < 25.0 && rich.score.unwrap() > 50.0, "{poor:?} {rich:?}");
        assert!(["good", "like"].iter().all(|word| poor.repeated.iter().any(|said| said == word)));
    }

    #[test]
    fn too_little_to_judge_gets_no_score() {
        let short = of("I like films. They are good.");
        assert_eq!((short.score, short.skipped), (None, Some("insufficient_evidence")));
        assert_eq!(of("").content_words, 0);
    }
}
