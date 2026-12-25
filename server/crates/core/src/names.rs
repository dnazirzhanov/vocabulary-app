//! Names people see: a learner's (ADR 0057) and a group's. Learners may be minors, so a name
//! carries nothing that reaches them outside the app (no links, e-mail or phone-like digits) and
//! nothing rude (ADR 0011).

use std::collections::HashSet;
use std::sync::LazyLock;

/// Why a name is refused: the code the web app knows, and what it says.
pub type Refused = (&'static str, &'static str);

const NOT_NOW: Refused = ("name_not_allowed", "Choose another name");

pub fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn link_like(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("http") || lower.contains("www")
}

/// Letters and digits of any language, spaces, hyphens and apostrophes, 2–20 characters; a dot
/// only ends a word («Анна К.»); not a number.
pub fn clean(raw: &str) -> Result<String, Refused> {
    let invalid = |message| Err(("invalid_name", message));
    let name = squash(raw);
    let joins = |c: char| matches!(c, ' ' | '\'' | '‘' | '’' | '.' | '-');
    let dot_inside = name.split('.').skip(1).any(|rest| rest.chars().next().is_some_and(|c| !c.is_whitespace()));
    let length = name.chars().count();
    if !(2..=20).contains(&length)
        || !name.chars().all(|c| c.is_alphanumeric() || joins(c))
        || dot_inside
        || name.starts_with('.')
    {
        return invalid("Use 2–20 letters, digits, spaces or hyphens");
    }
    let digits = name.chars().filter(|c| c.is_numeric()).count();
    if digits >= 5 || digits == name.chars().filter(|c| !joins(*c)).count() {
        return invalid("A name cannot be a number");
    }
    if link_like(&name) {
        return invalid("A name cannot contain a link");
    }
    if is_rude(&name) { Err(NOT_NOW) } else { Ok(name) }
}

/// Found anywhere, also across spaces: never part of an ordinary word.
static ANYWHERE: LazyLock<Vec<String>> = LazyLock::new(|| listed(include_str!("names/anywhere.txt")).collect());
/// Only at the start of a word: inside one these letters are often innocent (Essex).
static STARTS: LazyLock<Vec<String>> = LazyLock::new(|| listed(include_str!("names/starts.txt")).collect());
/// A whole word only.
static WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| listed(include_str!("names/words.txt")).collect());

fn listed(text: &'static str) -> impl Iterator<Item = String> {
    text.lines().filter(|line| !line.is_empty()).map(collapse)
}

/// Whether a rude word is in the name, however it is spelled: folded to Cyrillic and to Latin, so
/// look-alike letters, digits for letters, stretched and spaced letters are caught.
pub fn is_rude(name: &str) -> bool {
    let lower = name.to_lowercase();
    [to_cyrillic as fn(char) -> char, to_latin].into_iter().any(|fold| {
        let spelled: String = lower.chars().map(fold).collect();
        let parts = || spelled.split(is_separator).filter(|part| !part.is_empty());
        let joined = collapse(&parts().collect::<String>());
        let rude = |word: &String| WORDS.contains(word) || STARTS.iter().any(|start| word.starts_with(start));
        ANYWHERE.iter().any(|stem| joined.contains(stem))
            || rude(&joined)
            || parts().map(collapse).any(|word| rude(&word))
    })
}

fn is_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\'' | '‘' | '’' | '.' | '-' | '_' | '*')
}

/// «fuuuck» as «fuck».
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

fn swap(c: char, from: &str, to: &str) -> char {
    from.chars().zip(to.chars()).find(|(known, _)| *known == c).map_or(c, |(_, other)| other)
}

fn to_cyrillic(c: char) -> char {
    swap(c, "abcehkmoptxy306ё", "авсенкмортхузобе")
}

fn to_latin(c: char) -> char {
    swap(c, "авсеёкмнортхуіı013457$@", "abceekmhoptxyiioieastsa")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_names_are_kept() {
        for name in ["Анна К.", "O'g'il", "Ілияс", "Jean-Luc", " Аида  2 ", "Essex", "Шебалин", "Ҷамшед"]
        {
            assert_eq!(clean(name), Ok(squash(name)), "{name}");
        }
    }

    #[test]
    fn a_name_cannot_reach_anyone_outside() {
        for name in ["А", "a@b.ru", "vk.com", "79001234567", "12 34", "www me", ".Аня", "x".repeat(21).as_str(), "a/b"]
        {
            assert_eq!(clean(name).map_err(|(code, _)| code), Err("invalid_name"), "{name}");
        }
    }

    #[test]
    fn rude_names_are_caught_however_spelled() {
        for name in ["s3x", "fuuuck", "s-e-x", "Cука", "f u c k", "5hit"] {
            assert_eq!(clean(name).map_err(|(code, _)| code), Err("name_not_allowed"), "{name}");
        }
    }
}
