//! A text to read: its paragraphs and its words.

use crate::cards::tokens;
use std::collections::HashSet;

/// An answer is at most this many words, whatever a question allows.
pub const MOST_ANSWER_WORDS: i16 = 500;

/// Pasted or photographed text as paragraphs: blank lines part them, a word hyphenated at a line's
/// end is joined, curly apostrophes are made straight, as [`tokens`] reads them.
pub fn paragraphs(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace(['’', '‘'], "'");
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut parts = vec![String::new()];
    for line in text.split('\n') {
        let part = parts.last_mut().unwrap_or_else(|| unreachable!("never empty"));
        if line.trim().is_empty() {
            if !part.trim().is_empty() {
                parts.push(String::new());
            }
            continue;
        }
        let cut = part.strip_suffix('-').is_some_and(|start| start.ends_with(word)) && line.starts_with(word);
        if cut {
            part.pop();
        } else {
            part.push('\n');
        }
        part.push_str(line);
    }
    let tidy = |part: &String| part.split_whitespace().collect::<Vec<_>>().join(" ");
    parts.iter().map(tidy).filter(|part| !part.is_empty()).collect()
}

/// Every word form, lowercase, in the order first met.
pub fn forms(body: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let forms = body.iter().flat_map(|part| tokens(part)).map(str::to_lowercase);
    forms.filter(|form| seen.insert(form.clone())).collect()
}

pub fn count_words(body: &[String]) -> usize {
    body.iter().map(|part| tokens(part).len()).sum()
}

/// Minutes to read: slower where learners are still decoding.
pub fn minutes(words: i32, level: Option<&str>) -> i32 {
    let speed = match level {
        Some("A1") => 150,
        Some("A2") => 170,
        Some("B2") => 210,
        Some("C1") => 230,
        _ => 190,
    };
    ((words + speed - 1) / speed).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_part_paragraphs_and_a_cut_word_is_joined() {
        let text = "The  sun was set-\nting over\r\nthe sea.\n \n\nIt’s late - very\n- late.";
        assert_eq!(paragraphs(text), ["The sun was setting over the sea.", "It's late - very - late."]);
        assert!(paragraphs(" \n\n ").is_empty());
    }

    #[test]
    fn forms_are_counted_once_and_words_every_time() {
        let body = paragraphs("The cat's hat.\n\nthe hat");
        assert_eq!(forms(&body), ["the", "cat's", "hat"]);
        assert_eq!(count_words(&body), 5);
    }

    #[test]
    fn even_a_line_takes_a_minute() {
        assert_eq!(
            (minutes(3, None), minutes(190, None), minutes(191, Some("B1")), minutes(300, Some("A1"))),
            (1, 1, 2, 2)
        );
    }
}
