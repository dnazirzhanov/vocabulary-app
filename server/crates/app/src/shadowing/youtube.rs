//! A learner's own exercises from YouTube videos (ADR 0097). YouTube's terms allow its own visible
//! player and nothing else: no downloading, no audio apart from the video.

use super::{Exercise, Sentence, exercise, not_found};
use axum::Json;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use slovar_kit::db::Param;
use slovar_kit::input::{Int, Path, Text};
use slovar_kit::{App, At, Body, Cx, Error, Result, Settings};
use std::time::Duration;
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

const MOST_OWN: i64 = 50;
const LONGEST_MS: i64 = 10 * 60 * 1000;

fn is_id(text: &str) -> bool {
    text.len() == 11 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The video's id from any usual form of a link, or as it is.
pub fn id_of(link: &str) -> Option<&str> {
    let link = link.trim();
    if is_id(link) {
        return Some(link);
    }
    let rest = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")).unwrap_or(link);
    let rest = ["www.", "m.", "music."].iter().find_map(|site| rest.strip_prefix(site)).unwrap_or(rest);
    let after = if let Some(rest) = rest.strip_prefix("youtu.be/") {
        Some(rest)
    } else {
        let rest = rest.strip_prefix("youtube.com/").or_else(|| rest.strip_prefix("youtube-nocookie.com/"))?;
        let path = ["shorts/", "embed/", "live/", "v/"].iter().find_map(|kind| rest.strip_prefix(kind));
        path.or_else(|| rest.strip_prefix("watch?")?.split('&').find_map(|part| part.strip_prefix("v=")))
    };
    after?.get(..11).filter(|id| is_id(id))
}

pub fn not_a_link() -> Error {
    Error::invalid("not_a_youtube_link", "Not a YouTube link")
}

#[derive(Deserialize)]
pub struct Link {
    url: Text<1, 500>,
}

#[derive(Serialize)]
pub struct Video {
    youtube_id: String,
    title: String,
    author: String,
    thumbnail_url: String,
}

fn thumbnail(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

/// Whether YouTube's player may show this video here, with its title: oEmbed answers only for a
/// public video that allows embedding.
pub async fn check(cx: Cx, Body(link): Body<Link>) -> Result<Json<Video>> {
    let id = id_of(&link.url).ok_or_else(not_a_link)?.to_owned();
    let (app, settings) = (cx.app.clone(), cx.settings.clone());
    drop(cx);
    ask(&app, &settings, id).await.map(Json)
}

async fn ask(app: &App, settings: &Settings, id: String) -> Result<Video> {
    #[derive(Deserialize)]
    struct About {
        title: Option<String>,
        author_name: Option<String>,
    }
    let address = format!("{}/oembed", settings.youtube_url);
    let video = format!("https://www.youtube.com/watch?v={id}");
    let request = app.web.get(address).query(&[("url", video.as_str()), ("format", "json")]);
    let answer = request.timeout(Duration::from_secs(5)).send().await;
    let answer = answer.map_err(|_| Error::new(503, "youtube_unreachable", "YouTube did not answer"))?;
    if answer.status() == 503 {
        return Err(Error::new(503, "youtube_unreachable", "YouTube did not answer"));
    }
    if answer.status() != 200 {
        return Err(Error::missing("video_unavailable", "The video is private, gone or not embeddable"));
    }
    let about: About = answer.json().await?;
    let short = |text: Option<String>, most| text.unwrap_or_default().chars().take(most).collect();
    Ok(Video {
        title: short(about.title, 256),
        author: short(about.author_name, 128),
        thumbnail_url: thumbnail(&id),
        youtube_id: id,
    })
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Difficulty {
    #[default]
    Beginner,
    Intermediate,
    Advanced,
}

impl Difficulty {
    fn code(self) -> &'static str {
        match self {
            Self::Beginner => "beginner",
            Self::Intermediate => "intermediate",
            Self::Advanced => "advanced",
        }
    }
}

type Ms = Int<0, 86_400_000>;

#[derive(Deserialize)]
struct SentenceIn {
    start_ms: Ms,
    end_ms: Ms,
    text: Text<1, 300>,
}

/// 1 to 200 of them.
#[derive(Deserialize)]
#[serde(try_from = "Vec<SentenceIn>")]
struct Sentences(Vec<SentenceIn>);

impl TryFrom<Vec<SentenceIn>> for Sentences {
    type Error = &'static str;
    fn try_from(all: Vec<SentenceIn>) -> Result<Self, &'static str> {
        if (1..=200).contains(&all.len()) { Ok(Self(all)) } else { Err("1 to 200 sentences") }
    }
}

impl Sentences {
    /// In order, one after another, inside a part of at most ten minutes.
    fn checked(self, start: i64, end: i64) -> Result<Vec<Sentence>> {
        if end <= start || end - start > LONGEST_MS {
            return Err(Error::invalid("clip_too_long", "The part must be up to 10 minutes"));
        }
        let mut previous = start;
        let check = |sentence: SentenceIn| {
            let (from, to) = (sentence.start_ms.0, sentence.end_ms.0);
            if from < previous || to <= from {
                return Err(Error::invalid("invalid_sentences", "Sentences must follow one another"));
            }
            if to > end {
                return Err(Error::invalid("invalid_sentences", "A sentence is outside the part"));
            }
            previous = to;
            Ok(Sentence { start_ms: from, end_ms: to, text: sentence.text.into_inner() })
        };
        self.0.into_iter().map(check).collect()
    }
}

fn transcript(sentences: &[Sentence]) -> String {
    sentences.iter().map(|sentence| sentence.text.as_str()).collect::<Vec<_>>().join(" ")
}

#[derive(Deserialize)]
pub struct New {
    youtube_id: Text<11, 11>,
    title: Text<1, 200>,
    #[serde(default)]
    author: Text<0, 128>,
    #[serde(default)]
    difficulty: Difficulty,
    clip_start_ms: Ms,
    clip_end_ms: Ms,
    sentences: Sentences,
}

pub async fn create(cx: Cx, Body(new): Body<New>) -> Result<(StatusCode, Json<Exercise>)> {
    const SQL: &str = concat!(
        "INSERT INTO shadowing_exercises (id, slug, title, description, difficulty, language, duration_ms, transcript,
            sentences, speaker, audio_path, audio_mime_type, display_order, is_active, created_at, source, youtube_id,
            clip_start_ms, clip_end_ms, thumbnail_url, created_by)
        SELECT $2::uuid, $3::text, $4::text, '', $5::text, 'en', $6::int, $7::text, $8::json, $9::text, '', '', 0, true,
            $10::timestamptz, 'youtube', $11::text, $12::int, $13::int, $14::text, $1::uuid
        WHERE (SELECT count(*) FROM shadowing_exercises WHERE created_by = $1 AND is_active) < $15::int8
        RETURNING ",
        exercise!()
    );
    if !is_id(&new.youtube_id) {
        return Err(not_a_link());
    }
    let (start, end) = (new.clip_start_ms.0, new.clip_end_ms.0);
    let sentences = new.sentences.checked(start, end)?;
    let (id, video) = (Uuid::new_v4(), new.youtube_id.into_inner());
    let slug = format!("yt-{video}-{}", &id.simple().to_string()[..8]);
    let author = Some(&*new.author).filter(|author| !author.is_empty());
    let params: [Param<'_>; 15] = [
        &cx.user.id,
        &id,
        &slug,
        &&*new.title,
        &new.difficulty.code(),
        &((end - start) as i32),
        &transcript(&sentences),
        &Jsonb(&sentences),
        &author,
        &At(cx.now),
        &video,
        &(start as i32),
        &(end as i32),
        &thumbnail(&video),
        &MOST_OWN,
    ];
    let too_many = || Error::conflict("too_many_exercises", "At most 50 exercises of your own");
    let made = cx.db.first(SQL, &params).await?.ok_or_else(too_many)?;
    Ok((StatusCode::CREATED, Json(made)))
}

/// The learner's own, or why not.
async fn own(cx: &Cx, id: Uuid) -> Result<Exercise> {
    const SQL: &str = concat!("SELECT ", exercise!(), " FROM shadowing_exercises WHERE id = $2 AND is_active");
    let exercise: Exercise = cx.db.first(SQL, &[&cx.user.id, &id]).await?.ok_or_else(not_found)?;
    if exercise.mine { Ok(exercise) } else { Err(Error::new(403, "not_owner", "Only its owner can change it")) }
}

#[derive(Deserialize)]
pub struct Change {
    title: Option<Text<1, 200>>,
    difficulty: Option<Difficulty>,
    clip_start_ms: Option<Ms>,
    clip_end_ms: Option<Ms>,
    sentences: Option<Sentences>,
}

pub async fn update(cx: Cx, Path(id): Path<Uuid>, Body(change): Body<Change>) -> Result<Json<Exercise>> {
    const SQL: &str = concat!(
        "UPDATE shadowing_exercises SET title = coalesce($3, title), difficulty = coalesce($4, difficulty),
            sentences = coalesce($5, sentences), transcript = coalesce($6, transcript),
            clip_start_ms = $7, clip_end_ms = $8, duration_ms = $9
        WHERE id = $2 AND created_by = $1 RETURNING ",
        exercise!()
    );
    let exercise = own(&cx, id).await?;
    let (mut start, mut end, mut duration) = (exercise.clip_start_ms, exercise.clip_end_ms, exercise.duration_ms);
    let mut sentences = None;
    if let Some(sent) = change.sentences {
        // The part changes only with its sentences.
        start = change.clip_start_ms.map(|ms| ms.0 as i32).or(start);
        end = change.clip_end_ms.map(|ms| ms.0 as i32).or(end);
        let (from, to) = (start.unwrap_or(0), end.unwrap_or(0));
        sentences = Some(sent.checked(from.into(), to.into())?);
        duration = to - from;
    }
    let title = change.title.map(Text::into_inner);
    let text = sentences.as_deref().map(transcript);
    let difficulty = change.difficulty.map(Difficulty::code);
    let params: [Param<'_>; 9] =
        [&cx.user.id, &id, &title, &difficulty, &sentences.map(Jsonb), &text, &start, &end, &duration];
    cx.db.first(SQL, &params).await?.map(Json).ok_or_else(not_found)
}

/// Put away, not erased: a group's task that links it still says what it was.
pub async fn remove(cx: Cx, Path(id): Path<Uuid>) -> Result<StatusCode> {
    own(&cx, id).await?;
    cx.db.run("UPDATE shadowing_exercises SET is_active = false WHERE id = $1", &[&id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::id_of;

    #[test]
    fn every_usual_link_gives_the_video() {
        for link in [
            "dQw4w9WgXcQ",
            " https://www.youtube.com/watch?v=dQw4w9WgXcQ ",
            "https://www.youtube.com/watch?app=desktop&v=dQw4w9WgXcQ&t=42s",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "youtube.com/shorts/dQw4w9WgXcQ",
            "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=x",
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
            "http://www.youtube.com/live/dQw4w9WgXcQ?feature=share",
        ] {
            assert_eq!(id_of(link), Some("dQw4w9WgXcQ"), "{link}");
        }
        for link in
            ["", "https://vimeo.com/1", "https://evil.com/watch?v=dQw4w9WgXcQ", "youtube.com/@name", "watch?v=x"]
        {
            assert_eq!(id_of(link), None, "{link}");
        }
    }
}
