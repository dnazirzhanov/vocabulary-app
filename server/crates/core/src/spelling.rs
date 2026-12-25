//! Spelling with letter tiles (ADR 0016). A phrase's spaces, hyphens and apostrophes are fixed
//! gaps between the slots, never tiles.

use rand::Rng;
use rand::seq::{IndexedRandom, SliceRandom};
use unicode_normalization::UnicodeNormalization;

const MIN_TILES: usize = 15;
const MIN_DISTRACTORS: usize = 4;

/// Forgives what is not spelling: case and surrounding spaces. Never a misspelling.
pub fn normalize(answer: &str) -> String {
    answer.nfkc().collect::<String>().trim().to_lowercase()
}

pub fn is_correct(answer: &str, target: &str) -> bool {
    let target = normalize(target);
    !target.is_empty() && normalize(answer) == target
}

/// The letters to build, without a phrase's gaps.
pub fn letters(target: &str) -> String {
    normalize(target).chars().filter(char::is_ascii_lowercase).collect()
}

/// A phrase's fixed gaps: how many letters come before each, and the character.
pub fn separators(target: &str) -> Vec<(usize, char)> {
    let mut before = 0;
    let mut gaps = Vec::new();
    for char in normalize(target).chars() {
        if char.is_ascii_lowercase() {
            before += 1;
        } else {
            gaps.push((before, char));
        }
    }
    gaps
}

/// The letter bank: the word's letters and some that are not in it, in alphabetical order, unless
/// that order happens to spell the word.
pub fn tiles(target: &str, rng: &mut impl Rng) -> Vec<String> {
    let word = letters(target);
    let absent: Vec<char> = ('a'..='z').filter(|letter| !word.contains(*letter)).collect();
    let count = MIN_TILES.max(word.len() + MIN_DISTRACTORS);
    let mut bank: Vec<char> = word.chars().collect();
    bank.extend(absent.sample(rng, count - word.len()));
    bank.sort_unstable();
    if word.len() > 1 {
        // An order that hides the word is found at once in practice.
        while bank.iter().collect::<String>().contains(&word) {
            bank.shuffle(rng);
        }
    }
    bank.into_iter().map(String::from).collect()
}
