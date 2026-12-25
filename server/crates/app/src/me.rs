//! The learner's own settings.

use crate::promise::{self, Time};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use slovar_core::{names, promise as rules};
use slovar_kit::input::{Int, Text};
use slovar_kit::settings::listed;
use slovar_kit::{App, At, Body, Cx, Error, Result};
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new().route("/api/me", get(show).patch(update)).route("/api/me/wording-reports", post(report_wording))
}

#[derive(Serialize)]
pub struct Me {
    id: Uuid,
    name: Option<String>,
    content_editor: bool,
    reading: bool,
    mentor: bool,
    speaking: bool,
    writing: bool,
    daily_target_words: Option<i16>,
    study_days_per_week: i16,
    ramp_enabled: bool,
    ui_language: Option<String>,
    language: Option<String>,
    notify_morning: bool,
    notify_afternoon: bool,
    notify_report: bool,
    notify_deadline: bool,
    onboarded: bool,
    onboarded_at: Option<At>,
    promise: promise::PromiseOut,
}

fn me(cx: Cx, promise: &rules::Promise) -> Me {
    let (settings, today, user) = (&cx.settings, cx.today(), cx.user);
    let on = |list: &str| listed(list, &user.auth_subject);
    Me {
        id: user.id,
        content_editor: on(&settings.content_editors),
        reading: on(&settings.reading_testers),
        mentor: settings.mentor_tab && on(&settings.mentor_testers),
        speaking: on(&settings.speaking_testers),
        writing: on(&settings.writing_testers),
        daily_target_words: user.daily_target_words,
        study_days_per_week: user.study_days_per_week,
        ramp_enabled: user.ramp_enabled,
        ui_language: user.ui_language,
        language: user.language,
        notify_morning: user.notify_morning,
        notify_afternoon: user.notify_afternoon,
        notify_report: user.notify_report,
        notify_deadline: user.notify_deadline,
        onboarded: user.onboarded_at.is_some(),
        onboarded_at: user.onboarded_at.map(At),
        promise: promise::shown(promise, today),
        name: user.name,
    }
}

async fn show(mut cx: Cx) -> Result<Json<Me>> {
    remember_zone(&mut cx).await?; // the app asks on every open (ADR 0042)
    let promise = promise::of(&cx.db, &cx.user).await?;
    Ok(Json(me(cx, &promise)))
}

/// Keeps the device's zone: boards count each member's days in it and notifications come by its
/// clock. Only one PostgreSQL knows, so no query can fail on it.
pub async fn remember_zone(cx: &mut Cx) -> Result<()> {
    const SQL: &str = "UPDATE users SET time_zone = $2
        WHERE id = $1 AND EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $2)";
    if let Some(zone) = cx.sent_zone.clone().filter(|zone| cx.user.time_zone.as_ref() != Some(zone))
        && cx.db.run(SQL, &[&cx.user.id, &zone]).await? > 0
    {
        cx.user.time_zone = Some(zone);
    }
    Ok(())
}

/// The languages the app's text comes in (ADR 0055).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    Ru,
    Uz,
    Kk,
    Ky,
    Tg,
    En,
}

/// The languages a card's meaning comes in: English is what is learned, so it isn't one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardLanguage {
    Ru,
    Uz,
    Kk,
    Ky,
    Tg,
}

impl CardLanguage {
    /// By its code; Russian for one never chosen.
    pub fn of(code: Option<&str>) -> Self {
        match code {
            Some("uz") => Self::Uz,
            Some("kk") => Self::Kk,
            Some("ky") => Self::Ky,
            Some("tg") => Self::Tg,
            _ => Self::Ru,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::Uz => "uz",
            Self::Kk => "kk",
            Self::Ky => "ky",
            Self::Tg => "tg",
        }
    }
}

impl UiLanguage {
    pub fn code(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::Uz => "uz",
            Self::Kk => "kk",
            Self::Ky => "ky",
            Self::Tg => "tg",
            Self::En => "en",
        }
    }
}

/// Only what is sent is changed; `null` leaves it as it is.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Changes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily_target_words: Option<Int<1, 100>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub study_days_per_week: Option<Int<1, 7>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ramp_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify_morning: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify_afternoon: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify_report: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify_deadline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_language: Option<UiLanguage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<CardLanguage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Text<0, 60>>,
}

async fn update(mut cx: Cx, Body(changes): Body<Changes>) -> Result<Json<Me>> {
    cx.db.begin();
    apply(&mut cx, &changes).await?;
    let promise = promise::of(&cx.db, &cx.user).await?;
    cx.db.commit().await?;
    Ok(Json(me(cx, &promise)))
}

/// The settings sent, checked and stored; the caller commits (also sync, ADR 0061).
pub async fn apply(cx: &mut Cx, changes: &Changes) -> Result<()> {
    if let Some(name) = &changes.name {
        cx.user.name = Some(names::clean(name).map_err(|(code, message)| Error::invalid(code, message))?);
    }
    if let Some(days) = changes.study_days_per_week {
        // The old «days a week» is a promise of weekdays spread out (ADR 0039).
        let today = cx.today();
        promise::set_weekdays(&cx.db, &mut cx.user, rules::preset(days.0 as i16), today, Time::Keep).await?;
    }
    let user = &mut cx.user;
    let set = |field: &mut bool, sent: Option<bool>| *field = sent.unwrap_or(*field);
    set(&mut user.ramp_enabled, changes.ramp_enabled);
    set(&mut user.notify_morning, changes.notify_morning);
    set(&mut user.notify_afternoon, changes.notify_afternoon);
    set(&mut user.notify_report, changes.notify_report);
    set(&mut user.notify_deadline, changes.notify_deadline);
    if let Some(language) = changes.ui_language {
        user.ui_language = Some(language.code().into());
    }
    if let Some(language) = changes.language {
        user.language = Some(language.code().into());
    }
    if let Some(target) = changes.daily_target_words {
        user.daily_target_words = Some(target.0 as i16);
    }
    if user.onboarded_at.is_none() && user.daily_target_words.is_some() {
        // Choosing a pace finishes the first-run screens and starts the ramp's clock.
        user.onboarded_at = Some(cx.now);
    }
    const SQL: &str = "UPDATE users SET name = $2, ramp_enabled = $3, notify_morning = $4, notify_afternoon = $5,
            notify_report = $6, notify_deadline = $7, ui_language = $8, language = $9, daily_target_words = $10,
            onboarded_at = $11
        WHERE id = $1";
    cx.db
        .run(
            SQL,
            &[
                &user.id,
                &user.name,
                &user.ramp_enabled,
                &user.notify_morning,
                &user.notify_afternoon,
                &user.notify_report,
                &user.notify_deadline,
                &user.ui_language,
                &user.language,
                &user.daily_target_words,
                &user.onboarded_at.map(At),
            ],
        )
        .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wording {
    text: Text<1, 500>,
}

/// A line of the app's text that reads wrong, in this learner's language (ADR 0055); five a day.
async fn report_wording(cx: Cx, Body(body): Body<Wording>) -> Result<StatusCode> {
    const SQL: &str = "INSERT INTO wording_reports (id, user_id, ui_language, text, created_at)
        SELECT $1::uuid, $2::uuid, $3::text, $4::text, $5::timestamptz
        WHERE (SELECT count(*) FROM wording_reports WHERE user_id = $2 AND created_at > $5::timestamptz - interval '1 day') < 5";
    let kept = cx.db.run(SQL, &[&Uuid::new_v4(), &cx.user.id, &cx.user.ui_language, &&*body.text, &At(cx.now)]).await?;
    if kept == 0 {
        return Err(Error::new(429, "too_many_wording_reports", "Too many reports today"));
    }
    Ok(StatusCode::NO_CONTENT)
}
