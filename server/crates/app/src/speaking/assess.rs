//! From a recording to an assessment: Whisper hears it; the sound, Azure and a small model say how
//! it was; what they said is kept with the scores, so each can be explained.
//!
//! Without a transcript there is no assessment. Anything else that fails costs only its own part,
//! and the evidence says why: `{"skipped": "insufficient_evidence"}` is never written for an error.

use super::azure::{self, Pronounced};
use super::openai::{self, Coherence, Feedback, Grammar, Transcript, Unheard};
use crate::bank::{self, SpeakingQuestion};
use serde_json::{Map, Value, json};
use slovar_core::speech::hesitation::{Fluency, Source, analyse, fluency};
use slovar_core::speech::vocabulary::{self, Vocabulary};
use slovar_core::speech::wav::Sound;
use slovar_core::speech::{Timed, enough, evidence::Evidence, overall, round};
use slovar_kit::{App, At, Db, Result, Settings, log};
use std::fmt::Write;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

/// A recorded answer.
pub struct Answer<'a> {
    pub audio_id: Uuid,
    pub path: &'a str,
    pub kind: &'a str,
    pub exercise: &'a str,
    pub question: &'a str,
}

pub enum Outcome {
    Done(Box<Assessment>),
    /// Something that passes by itself: worth trying again.
    Busy(String),
    Failed(String),
}

/// All that is kept of an assessment.
pub struct Assessment {
    audio_id: Uuid,
    transcript: Transcript,
    pronunciation: Option<f64>,
    fluency: Option<f64>,
    vocabulary: Option<f64>,
    grammar: Option<f64>,
    coherence: Option<f64>,
    feedback: Option<Feedback>,
    evidence: Value,
}

/// A measure's result, or why there is none.
type Measured<T> = Result<T, String>;
const TOO_LITTLE: &str = "insufficient_evidence";

fn skipped(why: &str) -> Value {
    json!({"skipped": why})
}

/// Holds no database connection: most of it is waiting for others.
pub async fn assess(app: &App, answer: &Answer<'_>) -> Result<Outcome> {
    let settings = app.settings();
    let audio = app.storage()?.read(answer.path).await?;
    let question = bank::speaking(answer.question);
    let read_aloud = answer.exercise == "pronunciation";
    let sentence = question.filter(|_| read_aloud).and_then(|question| question.reference_text.as_deref());
    let has_key = |key: &Option<String>| key.as_ref().is_some_and(|key| !key.is_empty());
    let azure = has_key(&settings.azure_speech_key);

    let sound = async {
        if !azure {
            return Err("no_key".to_owned());
        }
        if read_aloud && sentence.is_none() {
            return Err("no_reference_text".to_owned());
        }
        to_sound(&audio).await.map_err(|why| format!("audio_conversion_failed:{why}"))
    };
    // A read sentence is scored against itself, so it needs no transcript: both at once.
    let pronounced = async {
        let sound = sound.await?;
        let read = match sentence {
            Some(sentence) => Some(azure::read_aloud(app, &settings, &sound, sentence).await),
            None => None,
        };
        Ok::<_, String>((sound, read))
    };
    let heard = openai::transcribe(app, &settings, audio.clone(), answer.kind);
    let (heard, pronounced) = tokio::join!(heard, pronounced);
    let heard = match heard {
        Ok(heard) => heard,
        Err(Unheard::Busy(why)) => return Ok(Outcome::Busy(format!("transcription_failed:{why}"))),
        Err(Unheard::Refused(why)) => return Ok(Outcome::Failed(format!("transcription_failed:{why}"))),
        Err(Unheard::Strange) => return Ok(Outcome::Failed("transcription_error:shape".to_owned())),
    };
    drop(audio);
    let spoken = heard.words.iter().filter(|word| !word.is_filler()).count();

    let (sound, pronounced) = match pronounced {
        Err(why) => (None, Err(why)),
        Ok((sound, Some(read))) => (Some(sound), read.map_err(|why| format!("azure:{why}"))),
        // Too little speech: Azure is not asked, nor paid.
        Ok((sound, None)) if !enough::pronunciation(spoken, heard.duration_ms) => {
            (Some(sound), Err(TOO_LITTLE.to_owned()))
        }
        Ok((sound, None)) => {
            let scored = azure::free_speech(app, &settings, &sound, &heard.words, heard.duration_ms).await;
            (Some(sound), scored.map_err(|why| format!("azure:{why}")))
        }
    };
    let fluency = if enough::fluency(spoken, heard.duration_ms) {
        Ok(measure_fluency(&heard, pronounced.as_ref().ok(), sound.as_ref()))
    } else {
        Err(TOO_LITTLE.to_owned())
    };
    drop(sound);

    // The words, grammar and ideas of a read sentence are ours, not the learner's.
    let words = if read_aloud { None } else { Some(measure_words(app, &settings, &heard, spoken, question).await) };
    let Words { vocabulary, evidence, grammar, coherence } = words.unwrap_or_else(|| Words::none("read_aloud"));

    let penalty = evidence.as_ref().map_or(0.0, Evidence::penalty);
    let vocabulary_score = vocabulary.as_ref().ok().and_then(|found| found.score);
    let measured = Measures { pronounced, fluency, vocabulary, grammar, coherence };
    let feedback = match question {
        Some(question) if enough::feedback(heard.words.len()) && has_key(&settings.openai_api_key) => {
            let evidence = measured.told();
            let said = openai::feedback(app, &settings, &question.text, &heard.text, &evidence).await;
            said.inspect_err(|why| log::warn("no feedback on a spoken answer", &[("why", (*why).into())])).ok()
        }
        _ => None,
    };
    let (pronunciation, azure_evidence) = match &measured.pronounced {
        // Too little of a sentence read: its words are shown, without a score.
        Ok(found) if read_aloud && !found.read_enough() => {
            let mut evidence = found.evidence();
            evidence.insert("score_withheld".into(), "sentence_not_read".into());
            (None, Value::Object(evidence))
        }
        Ok(found) => (Some(found.scores.pronunciation), Value::Object(found.evidence())),
        Err(why) => (None, skipped(why)),
    };
    let kept = |found: Result<Value, &String>| found.unwrap_or_else(|why| skipped(why));
    let all = json!({
        "whisper": heard.raw,
        "azure_pa": azure_evidence,
        "fluency": kept(measured.fluency.as_ref().map(|found| json!(found))),
        "vocabulary": kept(measured.vocabulary.as_ref().map(|found| words_evidence(found, evidence.as_ref(), penalty))),
        "grammar": kept(measured.grammar.as_ref().map(|found| found.raw.clone())),
        "coherence": kept(measured.coherence.as_ref().map(|found| found.raw.clone())),
        "feedback": feedback.as_ref().map_or_else(|| skipped(TOO_LITTLE), |found| found.raw.clone()),
    });
    Ok(Outcome::Done(Box::new(Assessment {
        audio_id: answer.audio_id,
        pronunciation,
        fluency: measured.fluency.ok().map(|found| found.score),
        // Each confirmed misused word costs a little; the evidence says which.
        vocabulary: vocabulary_score.map(|score| round((score - penalty).max(0.0), 1)),
        grammar: measured.grammar.ok().map(|found| found.score),
        coherence: measured.coherence.ok().map(|found| found.score),
        feedback,
        evidence: all,
        transcript: heard,
    })))
}

fn words_evidence(found: &Vocabulary, quoted: Option<&Evidence>, penalty: f64) -> Value {
    let mut all = match json!(found) {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    if let Some(quoted) = quoted {
        all.insert("evidence".into(), json!(quoted));
    }
    if penalty > 0.0 {
        all.insert("misuse_penalty".into(), penalty.into());
    }
    Value::Object(all)
}

/// Word times come from Azure, which hears where a word really is, when it timed most of them;
/// else from Whisper, whose words still say where sentences end and which fillers it heard.
fn measure_fluency(heard: &Transcript, pronounced: Option<&Pronounced>, sound: Option<&Sound>) -> Fluency {
    let timed: Vec<Timed> = pronounced
        .iter()
        .flat_map(|found| &found.words)
        .filter_map(|word| Some(Timed { text: word.word.clone(), start_ms: word.start_ms?, end_ms: word.end_ms? }))
        .collect();
    let spoken = heard.words.iter().filter(|word| !word.is_filler()).count();
    let by_azure = timed.len() as f64 >= 0.6 * spoken.max(1) as f64;
    let (words, source) = if by_azure { (&timed, Source::Azure) } else { (&heard.words, Source::Whisper) };
    let azure = pronounced.filter(|_| by_azure).map(|found| found.scores.fluency);
    fluency(analyse(words, &heard.words, sound, source), azure)
}

struct Words {
    vocabulary: Measured<Vocabulary>,
    evidence: Option<Evidence>,
    grammar: Measured<Grammar>,
    coherence: Measured<Coherence>,
}

impl Words {
    fn none(why: &str) -> Self {
        let (vocabulary, grammar, coherence) = (Err(why.to_owned()), Err(why.to_owned()), Err(why.to_owned()));
        Self { vocabulary, evidence: None, grammar, coherence }
    }
}

/// What the learner said and how well it was put: three questions to the model, asked at once.
async fn measure_words(
    app: &App,
    settings: &Settings,
    heard: &Transcript,
    spoken: usize,
    question: Option<&SpeakingQuestion>,
) -> Words {
    let vocabulary =
        if enough::vocabulary(spoken) { Ok(vocabulary::of(&heard.text)) } else { Err(TOO_LITTLE.to_owned()) };
    let key = settings.openai_api_key.as_ref().is_some_and(|key| !key.is_empty());
    let count = heard.words.len();
    let allowed = |is_enough: bool| match (is_enough, key) {
        (true, true) => Ok(()),
        (false, _) => Err(TOO_LITTLE.to_owned()),
        (true, false) => Err("no_key".to_owned()),
    };
    let error = |why: &str| format!("error:{why}");
    let grammar = async {
        allowed(enough::grammar(count))?;
        openai::grammar(app, settings, &heard.text).await.map_err(error)
    };
    let coherence = async {
        allowed(enough::coherence(count) && question.is_some())?;
        let question = question.map_or("", |question| &question.text);
        openai::coherence(app, settings, question, &heard.text).await.map_err(error)
    };
    let evidence = async {
        if !key || !vocabulary.as_ref().is_ok_and(|found| found.score.is_some()) {
            return None;
        }
        // The score stands without it; only the quotes are missing.
        openai::vocabulary(app, settings, &heard.text).await.ok()
    };
    let (grammar, coherence, evidence) = tokio::join!(grammar, coherence, evidence);
    Words { vocabulary, evidence, grammar, coherence }
}

struct Measures {
    pronounced: Measured<Pronounced>,
    fluency: Measured<Fluency>,
    vocabulary: Measured<Vocabulary>,
    grammar: Measured<Grammar>,
    coherence: Measured<Coherence>,
}

impl Measures {
    /// What the measures found, for the model that writes to the learner: a line each.
    fn told(&self) -> String {
        let mut told = String::new();
        let mut line = |name: &str, text: Option<String>| {
            _ = writeln!(told, "{name}: {}", text.as_deref().unwrap_or("not available"));
        };
        let wrong = self.pronounced.as_ref().ok().map(|found| {
            let wrong = found.words.iter().filter(|word| word.error_type != "None").take(8);
            let named = wrong.map(|w| format!("{:?} ({}, accuracy {:.0}%)", w.word, w.error_type, w.accuracy_score));
            format!("[{}]", named.collect::<Vec<_>>().join(", "))
        });
        line("pronunciation_errors", Some(wrong.unwrap_or_else(|| "[] (not available)".to_owned())));
        let mistakes = self.grammar.as_ref().ok().map(|found| {
            let named = found.mistakes.iter().take(5);
            let named = named.map(|m| format!("original={:?}, correction={:?}, reason={:?}", m.said, m.better, m.why));
            format!("[{}]", named.collect::<Vec<_>>().join("; "))
        });
        line("grammar_errors", Some(mistakes.unwrap_or_else(|| "[]".to_owned())));
        line("fluency", self.fluency.as_ref().ok().map(fluency_told));
        let words = self.vocabulary.as_ref().ok().and_then(|found| {
            let p = &found.profile;
            Some(format!(
                "score={:.0}/100, level_profile={{A1-A2: {}, B1: {}, B2: {}, C1+: {}}}, variety_mattr={}, repeated={:?}",
                found.score?, p.basic, p.b1, p.b2, p.advanced, found.mattr, found.repeated
            ))
        });
        line("vocabulary", words);
        let coherence = self.coherence.as_ref().ok();
        line(
            "coherence",
            coherence.map(|found| format!("score={:.0}/100, justification={:?}", found.score, found.why)),
        );
        told
    }
}

/// With the longest pauses inside a phrase, and the words around them: what to comment on.
fn fluency_told(found: &Fluency) -> String {
    let mut worst: Vec<_> = found.pauses.iter().filter(|pause| pause.inside_phrase).collect();
    worst.sort_by_key(|pause| std::cmp::Reverse(pause.ms));
    let places = worst.iter().take(3).map(|p| format!("{}ms between {:?} and {:?}", p.ms, p.before, p.after));
    format!(
        "wpm={:.0}, silent_pauses={}, pauses_inside_phrase={}, filled_pauses_um_uh={}, mean_words_between_pauses={}, \
         score={:.0}/100, worst_pauses=[{}]",
        found.wpm,
        found.silent_pauses,
        found.pauses_inside_phrase,
        found.filled_pauses,
        found.mean_run_words,
        found.score,
        places.collect::<Vec<_>>().join("; ")
    )
}

/// Any recording a browser makes, as sound to measure. ffmpeg reads and writes through pipes: a
/// recording never touches the disk here.
async fn to_sound(audio: &[u8]) -> Result<Sound, &'static str> {
    let how = "-hide_banner -loglevel error -i pipe:0 -vn -ac 1 -ar 16000 -sample_fmt s16 -f wav pipe:1";
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(how.split(' ')).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut program = command.spawn().map_err(|_| "ffmpeg_missing")?;
    let (Some(mut into), Some(mut from)) = (program.stdin.take(), program.stdout.take()) else {
        return Err("ffmpeg_missing");
    };
    let convert = async {
        let mut wav = Vec::with_capacity(audio.len());
        // It may stop reading early (what follows the sound); that is no failure.
        let give = async move { _ = into.write_all(audio).await };
        let (read, ()) = tokio::join!(from.read_to_end(&mut wav), give);
        let ended = program.wait().await;
        (read.is_ok() && ended.is_ok_and(|status| status.success())).then_some(wav)
    };
    let wav = tokio::time::timeout(Duration::from_secs(60), convert).await.map_err(|_| "timeout")?;
    wav.and_then(Sound::read).ok_or("unreadable")
}

/// The assessment, its remarks, and the end of the work, all or nothing. An answer deleted
/// meanwhile keeps nothing.
pub async fn keep(db: &Db, job: Uuid, session: Uuid, found: &Assessment, now: At) -> Result<()> {
    const SQL: &str = "WITH job AS (UPDATE speaking_jobs SET status = 'done' WHERE id = $1),
        session AS (
            UPDATE speaking_sessions SET status = 'done', failure_reason = NULL, completed_at = $3
            WHERE id = $2 AND status NOT IN ('done', 'failed') RETURNING id
        ), kept AS (
            INSERT INTO speaking_assessments (id, session_id, audio_asset_id, transcript, transcript_words,
                pronunciation_score, fluency_score, vocabulary_score, grammar_score, coherence_score, overall_score,
                evidence)
            SELECT $4::uuid, id, $5::uuid, $6::text, $7::json, $8::float8, $9::float8, $10::float8, $11::float8,
                $12::float8, $13::float8, $14::json FROM session RETURNING id
        ) INSERT INTO speaking_feedback_items
            (id, assessment_id, category, severity, original_text, corrected_text, explanation)
        SELECT gen_random_uuid(), kept.id, i.* FROM kept,
            unnest($15::text[], $16::text[], $17::text[], $18::text[], $19::text[]) i";
    let heard = &found.transcript;
    let word = |(word, confidence): (&Timed, &f64)| json!({"word": word.text, "start_ms": word.start_ms, "end_ms": word.end_ms, "confidence": confidence});
    let words: Value = heard.words.iter().zip(&heard.confidence).map(word).collect();
    let scores = [found.pronunciation, found.fluency, found.vocabulary, found.grammar, found.coherence];
    let overall = overall(&scores);
    let items = found.feedback.as_ref().map_or(&[][..], |feedback| &feedback.items);
    let category: Vec<&str> = items.iter().map(|item| &*item.category).collect();
    let severity: Vec<&str> = items.iter().map(|item| &*item.severity).collect();
    let original: Vec<Option<&str>> = items.iter().map(|item| item.original_text.as_deref()).collect();
    let corrected: Vec<Option<&str>> = items.iter().map(|item| item.corrected_text.as_deref()).collect();
    let explanation: Vec<&str> = items.iter().map(|item| item.explanation.trim()).collect();
    let [pronunciation, fluency, vocabulary, grammar, coherence] = &scores;
    let id = Uuid::new_v4();
    let params: [slovar_kit::db::Param<'_>; 19] = [
        &job,
        &session,
        &now,
        &id,
        &found.audio_id,
        &heard.text,
        &words,
        pronunciation,
        fluency,
        vocabulary,
        grammar,
        coherence,
        &overall,
        &found.evidence,
        &category,
        &severity,
        &original,
        &corrected,
        &explanation,
    ];
    db.run(SQL, &params).await?;
    Ok(())
}
