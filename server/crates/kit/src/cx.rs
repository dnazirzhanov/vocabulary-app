//! The context of one request: the learner, the moment, their zone, and the database.

use crate::auth::{self, SignedIn, User};
use crate::db::{Db, Usage};
use crate::error::{Error, Result};
use crate::limits::Limit;
use crate::settings::Settings;
use crate::state::App;
use crate::wire::micros;
use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use slovar_core::days;
use std::sync::Arc;

pub struct Cx {
    pub app: App,
    pub settings: Arc<Settings>,
    pub db: Db,
    pub user: User,
    pub signed_in: SignedIn,
    /// The one moment of this request.
    pub now: Timestamp,
    /// The device's zone, for deciding which day it is; UTC when it didn't say.
    pub zone: TimeZone,
    /// The zone's name only if the device really sent one, for keeping (ADR 0042).
    pub sent_zone: Option<String>,
}

impl Cx {
    pub fn today(&self) -> Date {
        days::local_date(self.now, &self.zone)
    }

    /// Waits for another service without keeping a database connection meanwhile: a few slow
    /// answers from a model would otherwise stop everyone's lessons.
    pub async fn outside<T>(&mut self, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.db.let_go();
        let result = work.await;
        self.db.take_again(&self.app.pool).await?;
        result
    }

    pub fn count(&self, limit: &Limit, most: usize) -> Result<()> {
        self.app.limits.count(limit, self.user.id, most)
    }
}

impl FromRequestParts<App> for Cx {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let settings = app.settings();
        let now = now(&settings, &parts.headers)?;
        let usage = parts.extensions.get::<Arc<Usage>>().cloned().unwrap_or_default();
        let sent_zone = sent_zone(&parts.headers);
        let zone = sent_zone.as_deref().and_then(days::zone).unwrap_or(TimeZone::UTC);
        let db = Db::open(&app.pool, usage).await?;
        let (user, signed_in) = auth::sign_in(app, &settings, &parts.headers, &db).await?;
        Ok(Self { app: app.clone(), settings, db, user, signed_in, now, zone, sent_zone })
    }
}

fn sent_zone(headers: &HeaderMap) -> Option<String> {
    let name = headers.get("x-time-zone")?.to_str().ok()?;
    days::zone(name).map(|_| name.to_owned())
}

/// The server's time; in development a header may say another, so weeks can be tested in seconds.
pub fn now(settings: &Settings, headers: &HeaderMap) -> Result<Timestamp> {
    let Some(sent) = headers.get("x-dev-now").filter(|_| !settings.jwt) else {
        return Ok(micros(Timestamp::now()));
    };
    let wrong = || Error::new(400, "invalid_dev_now", "X-Dev-Now must be an ISO 8601 time with a UTC offset");
    let moment = sent.to_str().map_err(|_| wrong())?.parse::<Timestamp>().map_err(|_| wrong())?;
    Ok(micros(moment))
}
