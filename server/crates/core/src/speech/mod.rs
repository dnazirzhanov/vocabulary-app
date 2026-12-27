//! What can be said of a spoken answer from numbers alone: its pauses, its words, its scores.
//! What a service hears (words, their times, how they were pronounced) is passed in.

pub mod english;
pub mod evidence;
pub mod hesitation;
pub mod pieces;
pub mod vocabulary;
pub mod wav;

/// A word and when it was said, in ms from the start of the recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timed {
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl Timed {
    pub fn is_filler(&self) -> bool {
        is_filler(&self.text)
    }
}

/// A filled pause as Whisper writes it («Um,», «uh…»), not a real word.
pub fn is_filler(word: &str) -> bool {
    let bare = word.trim().trim_matches(['.', ',', '!', '?', ';', ':', '…', '-', '—', '"', '\'']);
    matches!(
        bare.to_lowercase().as_str(),
        "um" | "umm" | "uh" | "uhh" | "er" | "erm" | "ah" | "eh" | "hmm" | "hm" | "mm" | "mhm"
    )
}

/// How much speech each measure needs before its number means anything.
pub mod enough {
    pub fn fluency(words: usize, duration_ms: i64) -> bool {
        words >= 8 && duration_ms >= 4_000
    }
    pub fn pronunciation(words: usize, duration_ms: i64) -> bool {
        words >= 10 && duration_ms >= 3_000
    }
    pub fn vocabulary(words: usize) -> bool {
        words >= 40
    }
    pub fn grammar(words: usize) -> bool {
        words >= 5
    }
    pub fn coherence(words: usize) -> bool {
        words >= 10
    }
    pub fn feedback(words: usize) -> bool {
        words >= 8
    }
}

/// The mean of the scores there are.
pub fn overall(scores: &[Option<f64>]) -> Option<f64> {
    let there: Vec<f64> = scores.iter().flatten().copied().collect();
    (!there.is_empty()).then(|| round(there.iter().sum::<f64>() / there.len() as f64, 1))
}

/// To so many decimals, exactly: what a learner reads is what is kept.
pub fn round(value: f64, places: usize) -> f64 {
    format!("{value:.places$}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fillers_are_told_from_words() {
        assert!(["Um,", "uh…", " Hmm ", "ER"].iter().all(|word| is_filler(word)));
        assert!(!["umbrella", "her", "like", ""].iter().any(|word| is_filler(word)));
    }

    #[test]
    fn the_overall_score_is_the_mean_of_those_there_are() {
        assert_eq!(overall(&[Some(80.0), None, Some(71.5)]), Some(75.8));
        assert_eq!(overall(&[None, None]), None);
    }

    #[test]
    fn too_little_speech_gets_no_score() {
        assert!(!enough::pronunciation(9, 60_000) && !enough::pronunciation(50, 2_999));
        assert!(enough::pronunciation(10, 3_000));
        assert!(!enough::fluency(7, 60_000) && !enough::fluency(8, 3_999) && enough::fluency(8, 4_000));
        assert!(!enough::vocabulary(39) && enough::vocabulary(40));
        assert!(!enough::grammar(4) && enough::grammar(5));
    }
}
