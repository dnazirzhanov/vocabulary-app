//! Azure's pronunciation assessment, over its REST interface for short audio. What it documents,
//! and this follows: WAV 16 kHz mono only; at most 30 s; a reference text is required, so free
//! speech is scored against the learner's own words, piece by piece; prosody is en-US only. An EU
//! region (`AZURE_SPEECH_REGION`): recordings don't leave the EU.

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Serialize;
use serde_json::{Map, Value, json};
use slovar_core::speech::wav::Sound;
use slovar_core::speech::{Timed, pieces, round};
use slovar_kit::{App, Settings};
use std::time::Duration;

/// A sentence read aloud takes seconds; past Azure's limit there is only silence or noise.
const LONGEST_READ_MS: i64 = 29_500;
/// A read sentence gets a score if at least half of it was read.
const COMPLETE_ENOUGH: f64 = 50.0;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Phoneme {
    pub phoneme: String,
    pub accuracy_score: f64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Word {
    pub word: String,
    pub accuracy_score: f64,
    /// None, Mispronunciation, Omission, Insertion, `UnexpectedBreak`, `MissingBreak`, Monotone.
    pub error_type: String,
    /// Where it was heard, on the whole recording's clock; none for a word left out.
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_error: Option<String>,
    pub phonemes: Vec<Phoneme>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scores {
    pub accuracy: f64,
    pub fluency: f64,
    pub completeness: f64,
    pub prosody: Option<f64>,
    pub pronunciation: f64,
}

#[derive(Debug)]
pub struct Pronounced {
    pub scores: Scores,
    pub words: Vec<Word>,
    /// Of the whole answer, for the evidence.
    raw: Map<String, Value>,
}

impl Pronounced {
    pub fn read_enough(&self) -> bool {
        self.scores.completeness >= COMPLETE_ENOUGH && !self.words.is_empty()
    }

    pub fn evidence(&self) -> Map<String, Value> {
        let s = &self.scores;
        let mut raw = self.raw.clone();
        for (name, value) in [
            ("accuracy_score", json!(s.accuracy)),
            ("fluency_score", json!(s.fluency)),
            ("completeness_score", json!(s.completeness)),
            ("prosody_score", json!(s.prosody)),
            ("pronunciation_score", json!(s.pronunciation)),
            ("word_count", json!(self.words.len())),
            ("words", json!(self.words)),
        ] {
            raw.insert(name.to_owned(), value);
        }
        raw
    }
}

/// Why there is no result, as the evidence names it.
pub type Unscored = &'static str;
const NO_SPEECH: Unscored = "no_speech";

/// A sentence read out, against the sentence: words left out or added are marked.
pub async fn read_aloud(app: &App, settings: &Settings, sound: &Sound, sentence: &str) -> Result<Pronounced, Unscored> {
    let wav = sound.wav(0, LONGEST_READ_MS);
    let mut found = parse(&call(app, settings, wav, sentence, true).await?)?;
    found.raw.insert("mode".into(), "read_aloud".into());
    found.raw.insert("pieces".into(), 1.into());
    Ok(found)
}

/// Free speech, each piece against its own words. What was left out isn't marked: a word heard
/// differently from Whisper is their disagreement, not a word the learner skipped.
pub async fn free_speech(
    app: &App,
    settings: &Settings,
    sound: &Sound,
    words: &[Timed],
    total_ms: i64,
) -> Result<Pronounced, Unscored> {
    let pieces = pieces::plan(words, total_ms, pieces::MAX_MS);
    let mut found = Vec::new();
    for piece in &pieces {
        let said = &words[piece.words.clone()];
        // «Um» is a hesitation to count, not a word whose pronunciation to score.
        let text: Vec<&str> = said.iter().filter(|word| !word.is_filler()).map(|word| word.text.trim()).collect();
        if text.is_empty() {
            continue;
        }
        let wav = sound.wav(piece.start_ms, piece.end_ms);
        match parse(&call(app, settings, wav, &text.join(" "), false).await?) {
            Ok(scored) => found.push((shifted(scored, piece.start_ms), said.len() as f64)),
            // Noise or a cough is left out, not scored as zero.
            Err(NO_SPEECH) => {}
            Err(why) => return Err(why),
        }
    }
    if found.is_empty() {
        return Err(NO_SPEECH);
    }
    Ok(combined(found, pieces.len()))
}

async fn call(app: &App, settings: &Settings, wav: Vec<u8>, text: &str, miscue: bool) -> Result<Value, Unscored> {
    // As the documentation writes them: every value a string.
    let how = json!({
        "ReferenceText": text,
        "GradingSystem": "HundredMark",
        "Granularity": "Phoneme",
        "Dimension": "Comprehensive",
        "EnableMiscue": if miscue { "True" } else { "False" },
        "EnableProsodyAssessment": "True",
    });
    let url = format!("{}?language=en-US&format=detailed", settings.azure_stt_url());
    let request = app.web.post(url).timeout(Duration::from_secs(60));
    let request = request
        .header("Ocp-Apim-Subscription-Key", settings.azure_speech_key.as_deref().unwrap_or_default())
        .header("Content-Type", "audio/wav; codecs=audio/pcm; samplerate=16000")
        .header("Accept", "application/json")
        .header("Pronunciation-Assessment", BASE64_STANDARD.encode(how.to_string()));
    let answer = request.body(wav).send().await.map_err(|_| "connection_error")?;
    match answer.status().as_u16() {
        401 => Err("auth_failed"),
        429 => Err("rate_limited"),
        400.. => Err("api_error"),
        _ => answer.json().await.map_err(|_| "bad_response"),
    }
}

/// The scores of an item, a word or a phoneme: directly on it (REST) or in an object of their own
/// (the SDK's shape, which the documentation also shows).
fn scores(item: &Value) -> &Value {
    item.get("PronunciationAssessment").filter(|inside| inside.get("AccuracyScore").is_some()).unwrap_or(item)
}

fn number(item: &Value, key: &str) -> Option<f64> {
    item.get(key).and_then(Value::as_f64)
}

fn list<'a>(item: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    item.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn parse(said: &Value) -> Result<Pronounced, Unscored> {
    match said["RecognitionStatus"].as_str() {
        Some("Success") => {}
        Some("NoMatch" | "InitialSilenceTimeout" | "BabbleTimeout") => return Err(NO_SPEECH),
        _ => return Err("recognition_failed"),
    }
    let best = list(said, "NBest").next().ok_or(NO_SPEECH)?;
    let top = scores(best);
    let accuracy = number(top, "AccuracyScore").ok_or("bad_response")?;
    let score = |key: &str| number(top, key).unwrap_or(0.0);
    let text = ["Lexical", "Display"].iter().find_map(|key| best[key].as_str().filter(|text| !text.is_empty()));
    let mut raw = Map::new();
    raw.insert("recognition_status".into(), "Success".into());
    raw.insert("recognized_text".into(), text.unwrap_or("").into());
    raw.insert("snr".into(), said["SNR"].clone());
    Ok(Pronounced {
        scores: Scores {
            accuracy,
            fluency: score("FluencyScore"),
            completeness: score("CompletenessScore"),
            prosody: number(top, "ProsodyScore"),
            pronunciation: score("PronScore"),
        },
        words: list(best, "Words").map(word).collect(),
        raw,
    })
}

fn word(said: &Value) -> Word {
    let own = scores(said);
    let error_type = own["ErrorType"].as_str().filter(|kind| !kind.is_empty()).unwrap_or("None");
    // In units of 100 nanoseconds.
    let ms = |ticks: f64| (ticks / 10_000.0).round_ties_even() as i64;
    let heard = number(said, "Offset").zip(number(said, "Duration")).filter(|_| error_type != "Omission");
    let phoneme = |said: &Value| Phoneme {
        phoneme: said["Phoneme"].as_str().unwrap_or("").to_owned(),
        accuracy_score: number(scores(said), "AccuracyScore").unwrap_or(0.0),
    };
    let breaks = list(&said["Feedback"]["Prosody"]["Break"], "ErrorTypes").filter_map(Value::as_str);
    Word {
        word: said["Word"].as_str().unwrap_or("").to_owned(),
        accuracy_score: number(own, "AccuracyScore").unwrap_or(0.0),
        error_type: error_type.to_owned(),
        start_ms: heard.map(|(offset, _)| ms(offset)),
        end_ms: heard.map(|(offset, length)| ms(offset + length)),
        break_error: { breaks }.find(|kind| !matches!(*kind, "" | "None")).map(str::to_owned),
        phonemes: list(said, "Phonemes").map(phoneme).collect(),
    }
}

/// A piece's word times on the whole recording's clock.
fn shifted(mut piece: Pronounced, by_ms: i64) -> Pronounced {
    for word in &mut piece.words {
        word.start_ms = word.start_ms.map(|ms| ms + by_ms);
        word.end_ms = word.end_ms.map(|ms| ms + by_ms);
    }
    piece
}

/// Several pieces as one, each weighing as many words as were said in it.
fn combined(pieces: Vec<(Pronounced, f64)>, planned: usize) -> Pronounced {
    let mean = |score: fn(&Scores) -> Option<f64>| {
        let there = pieces.iter().filter_map(|(piece, words)| Some((score(&piece.scores)?, words)));
        let (sum, weight) =
            there.fold((0.0, 0.0), |(sum, weight), (score, words)| (sum + score * words, weight + words));
        (weight > 0.0).then(|| round(sum / weight, 1))
    };
    let scores = Scores {
        accuracy: mean(|s| Some(s.accuracy)).unwrap_or(0.0),
        fluency: mean(|s| Some(s.fluency)).unwrap_or(0.0),
        completeness: mean(|s| Some(s.completeness)).unwrap_or(0.0),
        prosody: mean(|s| s.prosody),
        pronunciation: mean(|s| Some(s.pronunciation)).unwrap_or(0.0),
    };
    let texts: Vec<&str> = pieces.iter().filter_map(|(piece, _)| piece.raw["recognized_text"].as_str()).collect();
    let mut raw = Map::new();
    raw.insert("mode".into(), "free_speech".into());
    raw.insert("pieces".into(), planned.into());
    raw.insert("pieces_scored".into(), pieces.len().into());
    raw.insert("recognized_text".into(), texts.join(" ").into());
    Pronounced { scores, raw, words: pieces.into_iter().flat_map(|(piece, _)| piece.words).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(accuracy: f64, words: &[&str]) -> Value {
        let word = |(n, text): (usize, &&str)| {
            json!({
                "Word": text, "AccuracyScore": accuracy, "ErrorType": "None",
                "Offset": n * 5_000_000, "Duration": 3_000_000,
                "Phonemes": [{"Phoneme": "ah", "AccuracyScore": 90.0}],
            })
        };
        json!({
            "RecognitionStatus": "Success", "SNR": 30.5,
            "NBest": [{
                "Lexical": words.join(" "), "AccuracyScore": accuracy, "FluencyScore": 80, "ProsodyScore": 70.0,
                "CompletenessScore": 100.0, "PronScore": accuracy,
                "Words": words.iter().enumerate().map(word).collect::<Vec<_>>(),
            }],
        })
    }

    #[test]
    fn scores_are_read_from_either_shape() {
        let flat = parse(&answer(91.0, &["the", "sea"])).unwrap();
        assert_eq!((flat.scores.accuracy, flat.scores.fluency, flat.scores.prosody), (91.0, 80.0, Some(70.0)));
        assert_eq!((flat.words[1].start_ms, flat.words[1].end_ms), (Some(500), Some(800)));
        assert_eq!(flat.words[0].phonemes[0].accuracy_score, 90.0);

        let nested = json!({
            "RecognitionStatus": "Success",
            "NBest": [{
                "PronunciationAssessment": {"AccuracyScore": 64.0, "PronScore": 60.0},
                "Words": [
                    {"Word": "sea", "PronunciationAssessment": {"AccuracyScore": 12.0, "ErrorType": "Mispronunciation"},
                     "Feedback": {"Prosody": {"Break": {"ErrorTypes": ["None", "UnexpectedBreak"]}}}},
                    {"Word": "cold", "Offset": 0, "Duration": 0,
                     "PronunciationAssessment": {"AccuracyScore": 0.0, "ErrorType": "Omission"}},
                ],
            }],
        });
        let nested = parse(&nested).unwrap();
        assert_eq!(nested.scores.pronunciation, 60.0);
        assert_eq!(nested.words[0].error_type, "Mispronunciation");
        assert_eq!(nested.words[0].break_error.as_deref(), Some("UnexpectedBreak"));
        assert_eq!(nested.words[1].start_ms, None, "a word left out was heard nowhere");
        assert!(!nested.read_enough());
    }

    #[test]
    fn silence_is_no_speech_not_a_low_score() {
        for status in ["NoMatch", "InitialSilenceTimeout", "BabbleTimeout"] {
            assert_eq!(parse(&json!({"RecognitionStatus": status})).unwrap_err(), NO_SPEECH);
        }
        assert_eq!(parse(&json!({"RecognitionStatus": "Success", "NBest": []})).unwrap_err(), NO_SPEECH);
        assert_eq!(parse(&json!({"RecognitionStatus": "Error"})).unwrap_err(), "recognition_failed");
        assert_eq!(parse(&json!({"RecognitionStatus": "Success", "NBest": [{}]})).unwrap_err(), "bad_response");
    }

    #[test]
    fn pieces_weigh_as_many_words_as_they_have_and_keep_the_recordings_clock() {
        let first = parse(&answer(90.0, &["a", "b", "c"])).unwrap();
        let second = shifted(parse(&answer(50.0, &["d"])).unwrap(), 20_000);
        let whole = combined(vec![(first, 3.0), (second, 1.0)], 3);
        assert_eq!(whole.scores.accuracy, 80.0);
        assert_eq!(whole.words[3].start_ms, Some(20_000));
        let evidence = whole.evidence();
        assert_eq!((&evidence["pieces"], &evidence["pieces_scored"]), (&json!(3), &json!(2)));
        assert_eq!(evidence["recognized_text"], "a b c d");
        assert_eq!(evidence["words"].as_array().unwrap().len(), 4);
    }
}
