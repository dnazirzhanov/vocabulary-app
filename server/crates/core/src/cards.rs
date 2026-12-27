//! A card's words, checked by plain code whoever wrote them: a learner, a teacher or a model.

/// Lowercase letters; a phrase's words joined by single spaces, hyphens or apostrophes, which a
/// spelling card shows as fixed gaps (ADR 0016).
pub fn valid_headword(word: &str) -> bool {
    word.split([' ', '\'', '-']).all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase()))
}

/// A headword as it is kept: lowercase, single spaces.
pub fn tidy_headword(raw: &str) -> String {
    crate::names::squash(&raw.to_lowercase())
}

/// One key for a word however it is written, so a deck never gets it twice (ADR 0019): case,
/// spaces and hyphens don't count (check-in, Check in), nor a plural ending on its last word. A
/// rare pair of different words may share a key (news/new); that only skips a card.
pub fn word_key(headword: &str) -> String {
    let words = tidy_headword(&headword.replace('-', " "));
    let start = words.rfind(' ').map_or(0, |space| space + 1);
    let last = &words[start..];
    let ends = |endings: &[&str]| endings.iter().any(|ending| last.ends_with(ending));
    let length = last.chars().count();
    let singular = match () {
        () if length > 4 && last.ends_with("ies") => format!("{}y", &last[..last.len() - 3]),
        () if length > 4 && ends(&["ses", "xes", "zes", "ches", "shes"]) => last[..last.len() - 2].to_owned(),
        () if length > 3 && last.ends_with('s') && !ends(&["ss", "us", "is"]) => last[..last.len() - 1].to_owned(),
        () => last.to_owned(),
    };
    format!("{}{singular}", &words[..start])
}

/// A topic as compared: case, «ё» and spacing don't make a new one.
pub fn topic_key(topic: &str) -> String {
    crate::names::squash(&topic.to_lowercase().replace('ё', "е")).chars().take(80).collect()
}

/// A longer translation with none of a language's own letters has probably come back in Russian.
const ENOUGH_TO_TELL: usize = 25;

/// Whether a meaning looks written in another language than the card's: only what plain code can
/// tell, the script and that language's own letters.
fn wrong_language(translation: &str, example_translation: &str, language: &str) -> bool {
    let cyrillic = translation.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c));
    if language == "uz" {
        return cyrillic || !translation.contains(|c: char| c.is_ascii_alphabetic());
    }
    if !cyrillic {
        return true;
    }
    let own = match language {
        "kk" => "әғқңөұүһі",
        "ky" => "ңөү",
        "tg" => "ғӣқӯҳҷ",
        _ => return false,
    };
    let together = format!("{translation} {example_translation}").to_lowercase();
    together.chars().count() >= ENOUGH_TO_TELL && !together.contains(|c| own.contains(c))
}

/// What a teacher should look at in a card: codes, explained by the web app.
pub fn flags(
    headword: &str,
    translation: &str,
    example: &str,
    language: &str,
    example_translation: &str,
) -> Vec<&'static str> {
    let mut found = Vec::new();
    let copied = translation.trim().to_lowercase() == headword.to_lowercase();
    if copied || wrong_language(translation, example_translation, language) {
        found.push("translation_wrong_language");
    }
    // Every word of the headword, or its stem, should be in the example (carried out → carry).
    let text = example.to_lowercase();
    let stem = |part: &str| -> String { part.chars().take(3.max(part.chars().count().saturating_sub(2))).collect() };
    if !headword.split([' ', '\'', '-']).all(|part| text.contains(&stem(part))) {
        found.push("example_without_word");
    }
    if example.chars().count() > 160 {
        found.push("example_long");
    }
    found
}

/// The sentences of a text: each ends with «.», «!» or «?» and a space.
pub fn sentences(text: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    for word in text.split_whitespace() {
        let ended = found.last().is_some_and(|sentence| sentence.ends_with(['.', '!', '?']));
        if ended {
            found.push(String::new());
        }
        if let Some(sentence) = found.last_mut() {
            if !sentence.is_empty() {
                sentence.push(' ');
            }
            sentence.push_str(word);
        }
    }
    found.retain(|sentence| !sentence.is_empty());
    found
}

/// The words of a text as a reader counts them: runs of Latin letters, one apostrophe inside.
pub fn tokens(text: &str) -> Vec<&str> {
    let letter = |c: char| c.is_ascii_alphabetic() || ('À'..='ÿ').contains(&c);
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(letter) {
        rest = &rest[start..];
        let mut end = rest.find(|c| !letter(c)).unwrap_or(rest.len());
        if let Some(after) = rest[end..].strip_prefix('\'')
            && after.starts_with(letter)
        {
            end += 1 + after.find(|c| !letter(c)).unwrap_or(after.len());
        }
        found.push(&rest[..end]);
        rest = &rest[end..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_has_one_key_however_it_is_written() {
        for (written, key) in [
            ("Check-in", "check in"),
            ("policies", "policy"),
            ("boxes", "box"),
            ("glaciers", "glacier"),
            ("bus", "bus"),
            ("glass", "glass"),
            ("analysis", "analysis"),
            ("boarding  passes", "boarding pass"),
            ("yes", "yes"),
        ] {
            assert_eq!(word_key(written), key, "{written}");
        }
    }

    #[test]
    fn a_headword_is_letters_joined_one_by_one() {
        for good in ["apple", "check in", "o'clock", "well-known"] {
            assert!(valid_headword(good), "{good}");
        }
        for bad in ["", "Apple", "check  in", "co2", "-a", "naïve", "a "] {
            assert!(!valid_headword(bad), "{bad}");
        }
    }

    #[test]
    fn doubtful_cards_are_flagged() {
        assert!(flags("carry out", "выполнять", "They carried out the plan.", "ru", "").is_empty());
        assert_eq!(
            flags("apple", "apple", "A pear.", "ru", ""),
            ["translation_wrong_language", "example_without_word"]
        );
        assert_eq!(flags("apple", "яблоко", "An apple.", "uz", ""), ["translation_wrong_language"]);
        let russian = flags("map", "карта, план местности", "A map.", "kk", "Это карта города.");
        assert_eq!(russian, ["translation_wrong_language"]);
    }

    #[test]
    fn text_is_cut_into_sentences_and_words() {
        assert_eq!(sentences(" One two.  Three?\nFour 1.5 "), ["One two.", "Three?", "Four 1.5"]);
        assert_eq!(tokens("Don't stop, café 24! rock'n'roll"), ["Don't", "stop", "café", "rock'n", "roll"]);
    }
}
