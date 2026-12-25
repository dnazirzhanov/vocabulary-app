//! Pauses and filled pauses («um», «uh») found in the sound itself, not only in the transcript.
//!
//! Whisper drops most fillers, even when asked to keep them, and stretches words over the silences
//! between them, so a measure built on it alone sees neither. Here the sound is marked, 20 ms at a
//! time, as voice or silence, by this recording's own quiet and loud parts. Between two words:
//! - silence is a pause;
//! - voice that no word covers is a filled pause, whether or not the transcript has it.
//!
//! A pause is *inside a phrase* unless a sentence or clause just ended or a linking word follows.
//! Pausing between ideas is natural; pausing while searching for a word is what costs fluency.

use super::wav::Sound;
use super::{Timed, round};
use serde::Serialize;
use std::ops::Range;

const FRAME_MS: i64 = 20;
const SILENT_MIN_MS: i64 = 250;
const LONG_MS: i64 = 1_000;
const FILLED_MIN_MS: i64 = 150;
/// Word boundaries are not exact to the frame: sound this close to a word is the word's.
const EDGE_MS: i64 = 40;
const LINKERS: &str = " and but so because or then well also although though however when while if which that after \
    before since actually anyway first firstly secondly finally besides therefore like ";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Silent,
    Filled,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pause {
    pub start_ms: i64,
    pub ms: i64,
    pub kind: Kind,
    pub inside_phrase: bool,
    /// The words around it; empty at the start or the end.
    pub before: String,
    pub after: String,
}

/// Whose word times were used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Azure,
    Whisper,
}

#[derive(Debug)]
pub struct Hesitations {
    pub pauses: Vec<Pause>,
    /// Without fillers.
    pub words: usize,
    /// From the first word's start to the last word's end.
    pub span_ms: i64,
    pub source: Source,
    /// Whether the sound itself was looked at, or only the gaps between words.
    pub audio: bool,
}

impl Hesitations {
    fn of(&self, kind: Kind) -> impl Iterator<Item = &Pause> {
        self.pauses.iter().filter(move |pause| pause.kind == kind)
    }
}

/// For each 20 ms: is there something like speech, for this recording?
fn voiced(sound: &Sound) -> Vec<bool> {
    let size = super::wav::RATE * FRAME_MS as usize / 1000;
    let (mut loudness, mut sum, mut seen) = (Vec::new(), 0.0, 0);
    for sample in sound.samples() {
        sum += sample * sample;
        seen += 1;
        if seen == size {
            loudness.push(20.0 * ((sum / size as f64).sqrt() + 1e-9).log10());
            (sum, seen) = (0.0, 0);
        }
    }
    let mut sorted = loudness.clone();
    sorted.sort_by(f64::total_cmp);
    let (floor, peak) = (percentile(&sorted, 0.10), percentile(&sorted, 0.95));
    // A third of the way to its loud parts, and at least 8 dB over its quiet ones, so a silent
    // recording has no «speech».
    let threshold = (floor + 8.0).max(floor + (peak - floor) / 3.0);
    loudness.into_iter().map(|db| db > threshold).collect()
}

fn percentile(sorted: &[f64], share: f64) -> f64 {
    let Some(last) = sorted.len().checked_sub(1) else { return 0.0 };
    let at = share * last as f64;
    let low = at as usize;
    sorted[low] + (sorted[(low + 1).min(last)] - sorted[low]) * at.fract()
}

/// The stretches of `within` where the voice is `value`.
fn runs(voiced: &[bool], value: bool, within: Range<i64>) -> Vec<Range<i64>> {
    let end = within.end.min(voiced.len() as i64);
    let (mut found, mut start) = (Vec::new(), None);
    for at in within.start.max(0)..end {
        if voiced[at as usize] == value {
            start.get_or_insert(at);
        } else if let Some(start) = start.take() {
            found.push(start..at);
        }
    }
    found.extend(start.map(|start| start..end));
    found
}

/// The pauses between `words` (timed, in order). `said`, Whisper's words with their punctuation and
/// fillers, tells where sentences end and where a filler was heard.
pub fn analyse(words: &[Timed], said: &[Timed], sound: Option<&Sound>, source: Source) -> Hesitations {
    let mut spoken: Vec<&Timed> = words.iter().filter(|w| !w.is_filler() && w.end_ms > w.start_ms).collect();
    spoken.sort_by_key(|word| word.start_ms);
    let (Some(first), Some(last)) = (spoken.first(), spoken.last()) else {
        return Hesitations { pauses: vec![], words: 0, span_ms: 0, source, audio: sound.is_some() };
    };
    let voiced = sound.map(voiced);
    let mut pauses = Vec::new();
    for pair in spoken.windows(2) {
        let (before, after) = (pair[0], pair[1]);
        let gap = before.end_ms..after.start_ms;
        if gap.end - gap.start < SILENT_MIN_MS.min(FILLED_MIN_MS) {
            continue;
        }
        let inside_phrase = inside_phrase(before, after, said);
        let mut pause = |start_ms: i64, end_ms: i64, kind| {
            let (before, after) = (bare(&before.text), bare(&after.text));
            pauses.push(Pause { start_ms, ms: end_ms - start_ms, kind, inside_phrase, before, after });
        };
        let Some(voiced) = &voiced else {
            if gap.end - gap.start >= SILENT_MIN_MS {
                pause(gap.start, gap.end, Kind::Silent);
            }
            continue;
        };
        let frames = (gap.start + EDGE_MS).div_euclid(FRAME_MS)..(gap.end - EDGE_MS).div_euclid(FRAME_MS);
        for (value, kind, least) in [(false, Kind::Silent, SILENT_MIN_MS), (true, Kind::Filled, FILLED_MIN_MS)] {
            for run in runs(voiced, value, frames.clone()) {
                if (run.end - run.start) * FRAME_MS >= least {
                    pause(run.start * FRAME_MS, run.end * FRAME_MS, kind);
                }
            }
        }
    }
    // Fillers Whisper did write down, where the sound did not already show one.
    for word in said.iter().filter(|word| word.is_filler()) {
        let middle = (word.start_ms + word.end_ms).div_euclid(2);
        let near = |p: &Pause| p.start_ms - 100 <= middle && middle <= p.start_ms + p.ms + 100;
        if pauses.iter().any(|pause| pause.kind == Kind::Filled && near(pause)) {
            continue;
        }
        // The first of several equally near, as everywhere here.
        let before = spoken.iter().filter(|w| w.end_ms <= middle).rev().max_by_key(|w| w.end_ms);
        let after = spoken.iter().filter(|w| w.start_ms >= middle).min_by_key(|w| w.start_ms);
        let inside_phrase = before.zip(after).is_some_and(|(before, after)| inside_phrase(before, after, said));
        let text = |word: Option<&&Timed>| word.map(|word| bare(&word.text)).unwrap_or_default();
        let ms = (word.end_ms - word.start_ms).max(FILLED_MIN_MS);
        let (before, after) = (text(before), text(after));
        pauses.push(Pause { start_ms: word.start_ms, ms, kind: Kind::Filled, inside_phrase, before, after });
    }
    pauses.sort_by_key(|pause| pause.start_ms);
    let span_ms = last.end_ms - first.start_ms;
    Hesitations { pauses, words: spoken.len(), span_ms, source, audio: voiced.is_some() }
}

fn bare(word: &str) -> String {
    word.trim().trim_matches(['.', ',', '!', '?', ';', ':', '…', '"', '\'', '«', '»', '(', ')']).to_lowercase()
}

fn inside_phrase(before: &Timed, after: &Timed, said: &[Timed]) -> bool {
    if LINKERS.contains(&format!(" {} ", bare(&after.text))) {
        return false;
    }
    // Punctuation lives in Whisper's words: the one ending nearest to the aligned word's end.
    let away = |word: &Timed| (word.end_ms - before.end_ms).abs();
    let near = said.iter().min_by_key(|word| away(word)).filter(|word| away(word) <= 400);
    !near.is_some_and(|word| word.text.trim_end().ends_with(['.', ',', '!', '?', ';', ':']))
}

/// 0 at `worst`, 1 at `best`, straight in between (either direction).
fn band(value: f64, worst: f64, best: f64) -> f64 {
    ((value - worst) / (best - worst)).clamp(0.0, 1.0)
}

#[derive(Debug, Serialize)]
pub struct Parts {
    pub rate: f64,
    pub silent: f64,
    pub filled: f64,
    pub run: f64,
}

/// The score with every number behind it.
#[derive(Debug, Serialize)]
pub struct Fluency {
    #[serde(skip)]
    pub score: f64,
    pub wpm: f64,
    pub silent_pauses: usize,
    pub long_pauses: usize,
    pub pauses_inside_phrase: usize,
    pub filled_pauses: usize,
    pub mean_run_words: f64,
    pub parts: Parts,
    pub our_score: f64,
    pub azure_fluency: Option<f64>,
    pub timing_source: Source,
    pub audio_analysed: bool,
    pub pauses: Vec<Pause>,
    pub pause_ratio: f64,
    pub word_count: usize,
}

/// 0–100 from four measures of fluency in a second language, averaged with Azure's own when there
/// is one: speech rate 60→130 words a minute; silent pauses 24→6 a minute, one inside a phrase
/// counting double; filled pauses 12→2 a minute; 3→10 words between pauses. A first calibration,
/// not validated by examiners.
pub fn fluency(found: Hesitations, azure: Option<f64>) -> Fluency {
    let minutes = found.span_ms.max(1) as f64 / 60_000.0;
    let words = found.words as f64;
    let rate = words / minutes;
    let silent: Vec<&Pause> = found.of(Kind::Silent).collect();
    let inside = silent.iter().filter(|pause| pause.inside_phrase).count();
    let filled = found.of(Kind::Filled).count();
    let run = words / (found.pauses.len() + 1) as f64;
    let parts = Parts {
        rate: band(rate, 60.0, 130.0),
        silent: band((silent.len() + inside) as f64 / minutes, 24.0, 6.0),
        filled: band(filled as f64 / minutes, 12.0, 2.0),
        run: band(run, 3.0, 10.0),
    };
    let ours = 100.0 * (parts.rate + parts.silent + parts.filled + parts.run) / 4.0;
    let paused: i64 = found.pauses.iter().map(|pause| pause.ms).sum();
    let [r, s, f, u] = [parts.rate, parts.silent, parts.filled, parts.run].map(|part| round(part, 2));
    Fluency {
        score: round(azure.map_or(ours, |azure| (ours + azure) / 2.0), 1),
        wpm: round(rate, 1),
        silent_pauses: silent.len(),
        long_pauses: silent.iter().filter(|pause| pause.ms >= LONG_MS).count(),
        pauses_inside_phrase: inside,
        filled_pauses: filled,
        mean_run_words: round(run, 1),
        parts: Parts { rate: r, silent: s, filled: f, run: u },
        our_score: round(ours, 1),
        azure_fluency: azure,
        timing_source: found.source,
        audio_analysed: found.audio,
        pause_ratio: round(paused as f64 / found.span_ms.max(1) as f64, 3),
        word_count: found.words,
        pauses: found.pauses,
    }
}
