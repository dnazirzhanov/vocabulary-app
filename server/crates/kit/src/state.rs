//! What the whole process shares.

use crate::auth::Keys;
use crate::db::{self, Db, Usage};
use crate::error::Result;
use crate::limits::Limits;
use crate::settings::Settings;
use deadpool_postgres::Pool;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

#[derive(Clone)]
pub struct App(Arc<Shared>);

pub struct Shared {
    settings: RwLock<Arc<Settings>>,
    pub pool: Pool,
    pub limits: Limits,
    pub keys: Keys,
    /// For calls to other services; connections are kept and reused.
    pub web: reqwest::Client,
    pub in_flight: AtomicUsize,
}

impl std::ops::Deref for App {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.0
    }
}

impl App {
    pub fn new(settings: Settings) -> Result<Self> {
        let pool = db::pool(&settings.database_url, settings.database_connections)?;
        let web = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self(Arc::new(Shared {
            settings: RwLock::new(Arc::new(settings)),
            pool,
            limits: Limits::default(),
            keys: Keys::default(),
            web,
            in_flight: AtomicUsize::new(0),
        })))
    }

    pub fn settings(&self) -> Arc<Settings> {
        self.settings.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// For tests: the settings from now on.
    pub fn change_settings(&self, settings: Settings) {
        *self.settings.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(settings);
    }

    /// A connection outside a request: the worker, the nightly work.
    pub async fn db(&self) -> Result<Db> {
        Db::open(&self.pool, Arc::new(Usage::default())).await
    }
}
