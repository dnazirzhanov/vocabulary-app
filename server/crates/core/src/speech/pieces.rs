//! Azure scores at most 30 s at once, so longer free speech is cut at the speaker's own pauses.

use super::Timed;
use std::ops::Range;

/// Azure's limit, less a margin for the silence kept around each piece.
pub const MAX_MS: i64 = 28_000;
/// Silence kept before and after a piece so its first and last words are not clipped.
const PAD_MS: i64 = 150;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub start_ms: i64,
    pub end_ms: i64,
    /// Which of the words are said in it.
    pub words: Range<usize>,
}

/// Pieces of at most `max_ms`, each ending at the longest pause available: never inside a word, so
/// every word is whole in exactly one piece.
pub fn plan(words: &[Timed], total_ms: i64, max_ms: i64) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut first = 0;
    while first < words.len() {
        let start_ms = (words[first].start_ms - PAD_MS).max(0);
        // The furthest word that still fits.
        let fits = |word: &Timed| word.end_ms + PAD_MS - start_ms <= max_ms;
        let mut last = first + 1 + words[first + 1..].iter().take_while(|word| fits(word)).count();
        if last < words.len() && last - first > 1 {
            // Not the end: cut at the longest pause, of the later half when there is one, so
            // pieces are not needlessly short.
            let gap = |at: &usize| (words[*at].start_ms - words[at - 1].end_ms, *at);
            let later = first + ((last - first) / 2).max(1)..last;
            last = later.max_by_key(gap).unwrap_or(last);
        }
        let end = words[last - 1].end_ms;
        let end = if total_ms > 0 { total_ms.min(end + PAD_MS) } else { end };
        pieces.push(Piece { start_ms, end_ms: end.max(start_ms + 1), words: first..last });
        first = last;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech(count: usize, long_pause_every: usize) -> Vec<Timed> {
        let mut at = 0;
        let say = |n: usize| {
            let start_ms = at + if n > 0 && n.is_multiple_of(long_pause_every) { 1_200 } else { 100 };
            at = start_ms + 300;
            Timed { text: format!("w{n}"), start_ms, end_ms: at }
        };
        (0..count).map(say).collect()
    }

    #[test]
    fn a_long_answer_is_cut_at_the_longest_pauses_and_no_word_is_lost() {
        let words = speech(400, 13);
        let total = words[399].end_ms + 500;
        let pieces = plan(&words, total, MAX_MS);
        assert!(pieces.len() > 5);
        assert!(pieces.iter().all(|piece| piece.end_ms - piece.start_ms <= MAX_MS));
        let covered: Vec<usize> = pieces.iter().flat_map(|piece| piece.words.clone()).collect();
        assert_eq!(covered, (0..400).collect::<Vec<_>>());
        assert!(pieces[1..].iter().all(|piece| piece.words.start % 13 == 0));
    }

    #[test]
    fn one_word_longer_than_a_piece_is_a_piece_of_its_own() {
        let words = vec![
            Timed { text: "long".into(), start_ms: 0, end_ms: 40_000 },
            Timed { text: "word".into(), start_ms: 41_000, end_ms: 41_300 },
        ];
        assert_eq!(plan(&words, 42_000, MAX_MS).len(), 2);
        assert!(plan(&[], 0, MAX_MS).is_empty());
    }
}
