//! A YouTube video's English captions, fetched by the server with yt-dlp (ADR 0100): only their
//! text and times, no video and no audio. The owner accepted that this goes beyond what YouTube's
//! terms allow (27 November 2026).
//!
//! The channel's own English subtitles first, then YouTube's English speech recognition; never a
//! machine translation, whose words are not what is said. Each video is fetched once and kept for
//! everyone; one without English captions is kept as `none` for an hour. YouTube refusing the
//! server comes and goes: it is tried once more and never kept. Pasting the text stays for when
//! this finds nothing.

use super::youtube::{id_of, not_a_link};
use axum::Json;
use jiff::SignedDuration;
use serde::{Deserialize, Serialize};
use slovar_kit::input::Text;
use slovar_kit::limits::{HOUR, Limit};
use slovar_kit::{App, At, Body, Cx, Error, Result, Settings, log};
use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio_postgres::types::Json as Jsonb;

/// Each new video is one request to YouTube.
const VIDEOS: Limit = Limit {
    name: "youtube-captions",
    window: HOUR,
    code: "captions_limit",
    message: "Too many videos this hour; try again later",
};
const LONGEST: Duration = Duration::from_secs(25);
/// YouTube's refusals are often over a moment later.
const PAUSE: Duration = Duration::from_secs(2);
/// yt-dlp takes a hundred megabytes while it runs: one at a time.
static ONE_AT_A_TIME: Semaphore = Semaphore::const_new(1);
/// Several hours, a word to a cue; the rest is left out.
const MOST_CUES: usize = 20_000;
const LONGEST_CUE: usize = 500;
/// A word with no end given lasts this long at most; a longer silence after it is a pause.
const WORD_MS: i64 = 800;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Cue {
    start_ms: i64,
    end_ms: i64,
    text: String,
}

#[derive(Debug)]
struct Captions {
    /// `manual`: the channel's own subtitles; `auto`: YouTube's speech recognition.
    kind: &'static str,
    cues: Vec<Cue>,
    /// With `manual`: the speech recognition word by word, so the device can put each of the
    /// channel's words on the time it is said.
    words: Option<Vec<Cue>>,
}

#[derive(Deserialize)]
pub struct Asked {
    youtube_id: Text<1, 16>,
}

#[derive(Serialize)]
pub struct Transcript {
    kind: String,
    cues: Vec<Cue>,
    words: Option<Vec<Cue>>,
}

fn no_captions() -> Error {
    Error::missing("no_captions", "No captions found for this video")
}

pub async fn transcript(mut cx: Cx, Body(asked): Body<Asked>) -> Result<Json<Transcript>> {
    cx.count(&VIDEOS, cx.settings.youtube_captions_per_hour)?;
    let id = asked.youtube_id.into_inner();
    if id_of(&id) != Some(&id) {
        return Err(not_a_link());
    }
    const KEPT: &str = "SELECT kind, cues, words, fetched_at FROM youtube_transcripts WHERE youtube_id = $1";
    if let Some(kept) = cx.db.opt(KEPT, &[&id]).await? {
        let kind: String = kept.try_get(0)?;
        if kind != "none" {
            let words = kept.try_get::<_, Option<Jsonb<Option<Vec<Cue>>>>>(2)?.and_then(|words| words.0);
            let words = words.filter(|_| kind == "manual");
            let cues = kept.try_get::<_, Jsonb<Vec<Cue>>>(1)?.0;
            return Ok(Json(Transcript { cues, words, kind }));
        }
        if cx.now.duration_since(kept.try_get::<_, At>(3)?.0) < SignedDuration::from_hours(1) {
            return Err(no_captions());
        }
    }
    if !cx.settings.youtube_captions {
        return Err(no_captions());
    }
    let (app, settings) = (cx.app.clone(), cx.settings.clone());
    let found = cx.outside(patiently(&app, &settings, &id)).await?;
    const KEEP: &str = "INSERT INTO youtube_transcripts (youtube_id, kind, cues, words, fetched_at)
        VALUES ($1, $2, $3, $4, $5) ON CONFLICT (youtube_id) DO UPDATE
        SET kind = excluded.kind, cues = excluded.cues, words = excluded.words, fetched_at = excluded.fetched_at";
    let found = found.unwrap_or(Captions { kind: "none", cues: Vec::new(), words: None });
    let words = found.words.as_ref().map(Jsonb);
    cx.db.run(KEEP, &[&id, &found.kind, &Jsonb(&found.cues), &words, &At(cx.now)]).await?;
    if found.kind == "none" {
        return Err(no_captions());
    }
    Ok(Json(Transcript { kind: found.kind.into(), cues: found.cues, words: found.words }))
}

async fn patiently(app: &App, settings: &Settings, id: &str) -> Result<Option<Captions>> {
    let refused = || Error::new(503, "captions_refused", "YouTube did not give the captions now");
    let tries = async {
        let _turn = ONE_AT_A_TIME.acquire().await;
        for again in [true, false] {
            match download(app, settings, id).await {
                Ok(found) => return Ok(found),
                Err(why) => log::warn("captions not given", &[("video", id.into()), ("why", why.into())]),
            }
            if again {
                tokio::time::sleep(PAUSE).await;
            }
        }
        Err(refused())
    };
    tokio::time::timeout(LONGEST, tries).await.unwrap_or_else(|_| Err(refused()))
}

/// What yt-dlp says of a video, as much of it as matters here.
#[derive(Default, Deserialize)]
struct About {
    language: Option<String>,
    #[serde(default)]
    subtitles: Option<BTreeMap<String, Vec<Format>>>,
    #[serde(default)]
    automatic_captions: Option<BTreeMap<String, Vec<Format>>>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Format {
    ext: Option<String>,
    url: Option<String>,
}

impl About {
    /// Whose captions, and the track's formats; `None` when the video has no English of its own.
    fn track(&self) -> Option<(&'static str, &[Format])> {
        let own = self.subtitles.iter().flatten().filter(|(_, formats)| !formats.is_empty());
        let mut english: Vec<_> = own.filter(|(key, _)| *key == "en" || key.starts_with("en-")).collect();
        english.sort_by_key(|(key, _)| *key);
        if let Some((_, formats)) = english.first() {
            return Some(("manual", formats));
        }
        let auto = |key| self.recognised(key);
        // Without `en-orig`, automatic `en` is the speech recognition only when the video is
        // English; otherwise it is a translation.
        let spoken = self.language.as_deref().is_some_and(|language| language.starts_with("en"));
        auto("en-orig").or_else(|| auto("en").filter(|_| spoken)).map(|formats| ("auto", formats))
    }

    fn recognised(&self, key: &str) -> Option<&[Format]> {
        self.automatic_captions.as_ref()?.get(key).map(Vec::as_slice).filter(|formats| !formats.is_empty())
    }
}

async fn download(app: &App, settings: &Settings, id: &str) -> Result<Option<Captions>, String> {
    let mut asking = Command::new(&settings.yt_dlp);
    asking.args(["--dump-json", "--skip-download", "--no-playlist", "--no-warnings", "--quiet"]);
    asking.args(["--socket-timeout", "10", &format!("https://www.youtube.com/watch?v={id}")]);
    asking.stdin(Stdio::null()).kill_on_drop(true);
    let said = asking.output().await.map_err(|error| format!("yt-dlp could not run: {error}"))?;
    if !said.status.success() {
        return Err(String::from_utf8_lossy(&said.stderr).chars().take(300).collect());
    }
    let about: About = serde_json::from_slice(&said.stdout).map_err(|error| error.to_string())?;
    let Some((kind, formats)) = about.track() else { return Ok(None) };
    let cues = cues(app, formats).await?;
    if cues.is_empty() {
        return Ok(None);
    }
    let words = match about.recognised("en-orig") {
        // The lines alone still do, with their own times.
        Some(formats) if kind == "manual" => cues_or_none(app, formats).await,
        _ => None,
    };
    Ok(Some(Captions { kind, cues, words }))
}

async fn cues_or_none(app: &App, formats: &[Format]) -> Option<Vec<Cue>> {
    cues(app, formats).await.ok().filter(|words| !words.is_empty())
}

async fn cues(app: &App, formats: &[Format]) -> Result<Vec<Cue>, String> {
    let json3 = formats.iter().find(|format| format.ext.as_deref() == Some("json3"));
    let Some(url) = json3.and_then(|format| format.url.as_deref()) else { return Ok(Vec::new()) };
    let request = app.web.get(url).header("user-agent", "Mozilla/5.0").timeout(Duration::from_secs(10));
    let answer = request.send().await.and_then(reqwest::Response::error_for_status);
    let track: Track = match answer {
        Ok(answer) => answer.json().await.map_err(|error| error.without_url().to_string())?,
        Err(error) => return Err(error.without_url().to_string()),
    };
    Ok(track.cues())
}

/// YouTube's json3 captions.
#[derive(Deserialize)]
struct Track {
    #[serde(default)]
    events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    /// Set when the event only rolls the window.
    a_append: Option<i64>,
    #[serde(default)]
    t_start_ms: i64,
    #[serde(default)]
    d_duration_ms: i64,
    #[serde(default)]
    segs: Vec<Segment>,
}

#[derive(Deserialize)]
struct Segment {
    #[serde(default)]
    utf8: String,
    #[serde(rename = "tOffsetMs")]
    offset: Option<i64>,
}

impl Track {
    /// Each cue ends by the time the next begins. Speech recognition gives each word its own time:
    /// then each word is a cue, so a sentence starts and stops with its words, not with the line.
    /// The channel's own subtitles come by line.
    fn cues(self) -> Vec<Cue> {
        let mut cues: Vec<Cue> = Vec::new();
        for event in self.events.iter().filter(|event| event.a_append.unwrap_or(0) == 0) {
            let (start, end) = (event.t_start_ms, event.t_start_ms + event.d_duration_ms);
            if event.segs.len() > 1 && event.segs.iter().any(|segment| segment.offset.is_some()) {
                let times: Vec<i64> = event.segs.iter().map(|segment| start + segment.offset.unwrap_or(0)).collect();
                for (place, segment) in event.segs.iter().enumerate() {
                    let (at, upto) = (times[place], times.get(place + 1).copied().unwrap_or(end));
                    let word = |word: &str| Cue { start_ms: at, end_ms: upto.min(at + WORD_MS), text: word.into() };
                    cues.extend(spoken(&segment.utf8).split(' ').filter(|text| !text.is_empty()).map(word));
                }
                continue;
            }
            let text = spoken(&event.segs.iter().map(|segment| segment.utf8.as_str()).collect::<String>());
            if !text.is_empty() {
                cues.push(Cue { start_ms: start, end_ms: end, text });
            }
        }
        cues.sort_by_key(|cue| cue.start_ms);
        for place in 1..cues.len() {
            let next = cues[place].start_ms;
            let cue = &mut cues[place - 1];
            if next > cue.start_ms {
                cue.end_ms = cue.end_ms.min(next);
            }
        }
        cues.iter_mut().for_each(|cue| cue.end_ms = cue.end_ms.max(cue.start_ms + 1));
        cues.truncate(MOST_CUES);
        cues
    }
}

/// Without `[Music]` and `♪`: sounds, not words to say.
fn spoken(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('[') {
        out.push_str(before);
        out.push(' ');
        match after.split_once(']') {
            Some((_, after)) => rest = after,
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let words = out.replace('♪', " ").split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(LONGEST_CUE).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn track(about: Value) -> Option<(&'static str, String)> {
        let about: About = serde_json::from_value(about).expect("read");
        about.track().map(|(kind, formats)| (kind, formats[0].url.clone().unwrap_or_default()))
    }

    fn one(url: &str) -> Value {
        json!([{"ext": "json3", "url": url}])
    }

    #[test]
    fn the_channels_own_english_comes_first_and_a_translation_never() {
        let own = json!({"language": "en", "subtitles": {"en-GB": one("own"), "ru": one("russian")},
            "automatic_captions": {"en-orig": one("heard"), "en": one("heard")}});
        assert_eq!(track(own), Some(("manual", "own".into())));
        let heard = json!({"language": "en", "automatic_captions": {"en": one("heard")}});
        assert_eq!(track(heard), Some(("auto", "heard".into())));
        let original = json!({"automatic_captions": {"en-orig": one("heard"), "en": one("translated")}});
        assert_eq!(track(original), Some(("auto", "heard".into())));
        let russian = json!({"language": "ru", "automatic_captions": {"en": one("translated"), "ru": one("heard")}});
        assert_eq!(track(russian), None);
    }

    fn read(events: Value) -> Vec<(i64, i64, String)> {
        let track: Track = serde_json::from_value(json!({"events": events})).expect("read");
        track.cues().into_iter().map(|cue| (cue.start_ms, cue.end_ms, cue.text)).collect()
    }

    /// As YouTube's speech recognition comes: a window event, words with their offsets in a line
    /// whose time overlaps the next one's, `\n` events that only roll the window, `>>` for another
    /// speaker, and sounds.
    #[test]
    fn speech_recognition_comes_word_by_word() {
        let cues = read(json!([
            {"tStartMs": 0, "dDurationMs": 2290196, "id": 1},
            {"tStartMs": 0, "dDurationMs": 7320, "segs": [{"utf8": "Time"}, {"utf8": " feels", "tOffsetMs": 680}]},
            {"tStartMs": 4550, "dDurationMs": 2770, "aAppend": 1, "segs": [{"utf8": "\n"}]},
            {"tStartMs": 4560, "dDurationMs": 6720,
                "segs": [{"utf8": ">> [Music] 24"}, {"utf8": " hours ♪", "tOffsetMs": 840}]},
            {"tStartMs": 9000, "dDurationMs": 500, "segs": [{"utf8": "[Applause]"}]},
        ]));
        let expected =
            [(0, 680, "Time"), (680, 1480, "feels"), (4560, 5360, ">>"), (4560, 5360, "24"), (5400, 6200, "hours")];
        assert_eq!(cues, expected.map(|(start, end, text)| (start, end, text.to_owned())));
    }

    #[test]
    fn the_channels_own_subtitles_come_line_by_line() {
        let cues = read(json!([
            {"tStartMs": 120, "dDurationMs": 10560, "segs": [{"utf8": "Time feels the same."}]},
            {"tStartMs": 10680, "dDurationMs": 9830, "segs": [{"utf8": "But not for all."}]},
        ]));
        let expected = [(120, 10680, "Time feels the same."), (10680, 20510, "But not for all.")];
        assert_eq!(cues, expected.map(|(start, end, text)| (start, end, text.to_owned())));
    }
}
