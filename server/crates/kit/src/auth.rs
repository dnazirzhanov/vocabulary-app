//! Who is calling (ADR 0004, 0009): a Supabase token, or in development a name in a header.

use crate::db::{Db, Row};
use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::App;
use axum::http::HeaderMap;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use jsonwebtoken::jwk::{AlgorithmParameters, EllipticCurve, JwkSet};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use uuid::Uuid;

/// Supabase's own edge keeps its keys this long: a revoked one stops working as quickly here.
const KEYS_KEPT: Duration = Duration::from_secs(600);
/// An unknown key id asks again, but not more often than this.
const KEYS_ASKED_EVERY: Duration = Duration::from_secs(10);
/// What can't be undone asks for the password again (ADR 0043): the sign-in must be this recent.
const RECENT_SECONDS: f64 = 600.0;

#[derive(Clone, Debug)]
pub struct User {
    pub id: Uuid,
    pub auth_subject: String,
    pub name: Option<String>,
    pub time_zone: Option<String>,
    pub daily_target_words: Option<i16>,
    pub study_days_per_week: i16,
    pub ramp_enabled: bool,
    pub ui_language: Option<String>,
    pub language: Option<String>,
    pub notify_morning: bool,
    pub notify_afternoon: bool,
    pub notify_report: bool,
    pub notify_deadline: bool,
    pub onboarded_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

impl User {
    pub fn from_row(row: &Row) -> Self {
        Self {
            id: row.get("id"),
            auth_subject: row.get("auth_subject"),
            name: row.get("name"),
            time_zone: row.get("time_zone"),
            daily_target_words: row.get("daily_target_words"),
            study_days_per_week: row.get("study_days_per_week"),
            ramp_enabled: row.get("ramp_enabled"),
            ui_language: row.get("ui_language"),
            language: row.get("language"),
            notify_morning: row.get("notify_morning"),
            notify_afternoon: row.get("notify_afternoon"),
            notify_report: row.get("notify_report"),
            notify_deadline: row.get("notify_deadline"),
            onboarded_at: row.get("onboarded_at"),
            created_at: row.get("created_at"),
        }
    }

    /// The zone kept for them: what schedules and boards count their days in.
    pub fn zone(&self) -> TimeZone {
        self.time_zone.as_deref().and_then(slovar_core::days::zone).unwrap_or(TimeZone::UTC)
    }
}

/// When this session last proved who it is; `None` when the token doesn't say.
#[derive(Clone, Copy, Debug, Default)]
pub struct SignedIn(Option<f64>);

#[derive(Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    amr: Value,
}

/// The issuer's public keys, by id.
#[derive(Default)]
pub struct Keys(RwLock<Option<Kept>>);

struct Kept {
    keys: Arc<HashMap<String, (Algorithm, DecodingKey)>>,
    at: Instant,
}

impl Keys {
    async fn find(&self, app: &App, settings: &Settings, id: &str) -> Result<(Algorithm, DecodingKey)> {
        if let Some(kept) = self.0.read().await.as_ref() {
            let age = kept.at.elapsed();
            match kept.keys.get(id) {
                Some(key) if age < KEYS_KEPT => return Ok(key.clone()),
                None if age < KEYS_ASKED_EVERY => return Err(sign_in_again()),
                _ => {}
            }
        }
        let mut kept = self.0.write().await;
        // Someone else may have asked while this one waited.
        if kept.as_ref().is_none_or(|kept| kept.at.elapsed() >= KEYS_ASKED_EVERY) {
            let answer = app.web.get(settings.jwks_url()).timeout(Duration::from_secs(5)).send().await;
            let set: JwkSet = match answer.and_then(reqwest::Response::error_for_status) {
                Ok(answer) => answer.json().await.map_err(|_| sign_in_again())?,
                Err(_) => return Err(sign_in_again()),
            };
            let usable = set.keys.iter().filter_map(|jwk| {
                // Public-key algorithms only: a shared-secret token is refused.
                let algorithm = match &jwk.algorithm {
                    AlgorithmParameters::EllipticCurve(key) if key.curve == EllipticCurve::P256 => Algorithm::ES256,
                    AlgorithmParameters::RSA(_) => Algorithm::RS256,
                    _ => return None,
                };
                Some((jwk.common.key_id.clone()?, (algorithm, DecodingKey::from_jwk(jwk).ok()?)))
            });
            *kept = Some(Kept { keys: Arc::new(usable.collect()), at: Instant::now() });
        }
        kept.as_ref().and_then(|kept| kept.keys.get(id).cloned()).ok_or_else(sign_in_again)
    }

    pub async fn forget(&self) {
        *self.0.write().await = None;
    }
}

fn sign_in_again() -> Error {
    Error::new(401, "invalid_token", "Please sign in again")
}

/// The sign-in's own id, and when it was last proven.
async fn subject(app: &App, settings: &Settings, headers: &HeaderMap) -> Result<(String, SignedIn)> {
    if !settings.jwt {
        let name = headers.get("x-dev-user").map_or(Ok("local"), |value| value.to_str()).unwrap_or("");
        let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        if !(1..=32).contains(&name.len()) || !name.bytes().all(plain) {
            return Err(Error::new(400, "invalid_dev_user", "X-Dev-User must match [a-z0-9-]{1,32}"));
        }
        return Ok((format!("dev|{name}"), SignedIn(None)));
    }
    let header = headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or("");
    let token = match header.split_once(' ') {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() => token,
        _ => return Err(Error::new(401, "not_signed_in", "Sign in to continue")),
    };
    let issuer = settings.auth_issuer.as_deref().unwrap_or_default();
    let id = decode_header(token).ok().and_then(|header| header.kid).ok_or_else(sign_in_again)?;
    let (algorithm, key) = app.keys.find(app, settings, &id).await?;
    let mut rules = Validation::new(algorithm);
    rules.leeway = 0;
    rules.set_audience(&[&settings.auth_audience]);
    rules.set_issuer(&[issuer]);
    rules.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let claims = decode::<Claims>(token, &key, &rules).map_err(|_| sign_in_again())?.claims;
    if claims.sub.is_empty() {
        return Err(sign_in_again());
    }
    let methods = claims.amr.as_array().map_or(&[][..], Vec::as_slice);
    let latest = methods.iter().filter_map(|method| method.get("timestamp")?.as_f64()).reduce(f64::max);
    Ok((format!("supabase|{}", claims.sub), SignedIn(latest)))
}

/// The caller's row, made the first time they come.
pub async fn sign_in(app: &App, settings: &Settings, headers: &HeaderMap, db: &Db) -> Result<(User, SignedIn)> {
    let (subject, signed_in) = subject(app, settings, headers).await?;
    const FIND: &str = "SELECT * FROM users WHERE auth_subject = $1";
    if let Some(row) = db.opt(FIND, &[&subject]).await? {
        return Ok((User::from_row(&row), signed_in));
    }
    // An account deleted a moment ago: a phone still signed in must not bring it back.
    let deleted = db.opt("SELECT 1 FROM deleted_logins WHERE auth_subject = $1", &[&subject]).await?;
    if deleted.is_some() {
        return Err(sign_in_again());
    }
    let new = "INSERT INTO users (id, auth_subject) VALUES ($1, $2) ON CONFLICT (auth_subject) DO NOTHING";
    db.run(new, &[&Uuid::new_v4(), &subject]).await?;
    Ok((User::from_row(&db.one(FIND, &[&subject]).await?), signed_in))
}

/// For what can't be undone. A token that doesn't say when it was proven is not recent.
pub fn require_recent(settings: &Settings, signed_in: SignedIn) -> Result<()> {
    let now = Timestamp::now().as_second() as f64;
    if settings.jwt && signed_in.0.is_none_or(|at| now - at > RECENT_SECONDS) {
        return Err(Error::new(403, "reauth_required", "Enter your password again to continue"));
    }
    Ok(())
}
