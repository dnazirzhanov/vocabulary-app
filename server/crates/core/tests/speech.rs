//! Sixty-four answers measured by the Python app: the Rust gives the same numbers for each, to the
//! last digit. Two are real recordings with pauses and an «um» put where the file says.

#![allow(clippy::unwrap_used)]

use serde_json::Value;
use slovar_core::speech::hesitation::{Source, analyse, fluency};
use slovar_core::speech::wav::Sound;
use slovar_core::speech::{Timed, pieces};

fn timed(words: &Value) -> Vec<Timed> {
    let word = |word: &Value| Timed {
        text: word[0].as_str().unwrap().to_owned(),
        start_ms: word[1].as_i64().unwrap(),
        end_ms: word[2].as_i64().unwrap(),
    };
    words.as_array().unwrap().iter().map(word).collect()
}

#[test]
fn answers_are_measured_as_before() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/speech");
    let answers: Vec<Value> = serde_json::from_slice(&std::fs::read(folder.join("answers.json")).unwrap()).unwrap();
    assert_eq!(answers.len(), 64);
    for (n, answer) in answers.iter().enumerate() {
        let (words, said) = (timed(&answer["words"]), timed(&answer["said"]));
        let name = answer["sound"].as_str();
        let sound = name.map(|name| Sound::read(std::fs::read(folder.join(format!("{name}.wav"))).unwrap()).unwrap());
        let source = if answer["source"] == "azure" { Source::Azure } else { Source::Whisper };
        let found = fluency(analyse(&words, &said, sound.as_ref(), source), answer["azure"].as_f64());
        assert_eq!(serde_json::to_value(&found).unwrap(), answer["fluency"], "answer {n}");
        assert_eq!(found.score, answer["score"].as_f64().unwrap(), "answer {n}");
        let pieces = pieces::plan(&said, answer["total_ms"].as_i64().unwrap(), pieces::MAX_MS);
        let pieces: Vec<Value> =
            pieces.iter().map(|p| serde_json::json!([p.start_ms, p.end_ms, p.words.start, p.words.end])).collect();
        assert_eq!(Value::Array(pieces), answer["pieces"], "answer {n}");
    }
}
