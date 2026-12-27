//! The database. The server is 7 ms away from it, so what a request costs is its *trips*, not its
//! queries: queries that don't need each other's answers go together ([`together!`](crate::together)
//! on one [`Db`]) and share one trip. `trips` counts them, and tests hold each screen to a number.

use crate::error::{Error, Result};
use deadpool_postgres::{Manager, ManagerConfig, Object, RecyclingMethod, Runtime};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
pub use tokio_postgres::Row;
use tokio_postgres::types::ToSql;

pub type Param<'a> = &'a (dyn ToSql + Sync);

/// Something read from a row, by its columns' names. Written with [`record!`](crate::record).
pub trait Record: Sized {
    fn read(row: &Row) -> Result<Self>;
}

/// A struct and how it is read from a row: each field is the column of the same name.
#[macro_export]
macro_rules! record {
    ($(#[$meta:meta])* $vis:vis struct $name:ident { $($(#[$field_meta:meta])* $field_vis:vis $field:ident : $kind:ty),* $(,)? }) => {
        $(#[$meta])* $vis struct $name { $($(#[$field_meta])* $field_vis $field: $kind,)* }
        impl $crate::db::Record for $name {
            fn read(row: &$crate::db::Row) -> $crate::Result<Self> {
                Ok(Self { $($field: row.try_get(stringify!($field))?,)* })
            }
        }
    };
}

/// Runs queries that don't need each other's answers in one trip.
/// `let (decks, due) = together!(db.all(..), db.value(..))?;`
///
/// When several fail, the one written first is the answer, whichever the database returned first:
/// «not found» before «not allowed» is a decision, never a race.
///
/// Each query waits in memory of its own rather than inside its caller: a screen that asks for
/// screens of queries would otherwise grow until a thread's stack is full, which ends the process.
#[macro_export]
macro_rules! together {
    ($($query:expr),+ $(,)?) => {
        $crate::db::Together::result($crate::tokio::join!(biased; $($crate::db::apart(async { $query.await })),+))
    };
}

pub fn apart<'a, T>(
    query: impl Future<Output = T> + Send + 'a,
) -> std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>> {
    Box::pin(query)
}

/// Several results as one: all the values, or the first failure in the order written.
pub trait Together {
    type Values;
    fn result(self) -> Result<Self::Values>;
}

macro_rules! together_results {
    ($($value:ident)+) => {
        impl<$($value),+> Together for ($(Result<$value>,)+) {
            type Values = ($($value,)+);
            #[allow(non_snake_case)]
            fn result(self) -> Result<Self::Values> {
                let ($($value,)+) = self;
                Ok(($($value?,)+))
            }
        }
    };
}
together_results!(A);
together_results!(A B);
together_results!(A B C);
together_results!(A B C D);
together_results!(A B C D E);
together_results!(A B C D E F);
together_results!(A B C D E F G);
together_results!(A B C D E F G H);

/// What one request asked of the database.
#[derive(Debug, Default)]
pub struct Usage {
    pub queries: AtomicU32,
    /// Times the request waited for the database: queries sent together are one.
    pub trips: AtomicU32,
    pub micros: AtomicU64,
    waiting: AtomicU32,
}

/// One connection, for one request. Functions take `&Db`; several queries may be under way.
pub struct Db {
    /// Always there until dropped, but for [`Db::let_go`].
    conn: Option<Object>,
    pretend: bool,
    usage: Arc<Usage>,
    /// What was asked for and goes with the next query, so it costs no trip of its own.
    begin: AtomicBool,
    savepoint: AtomicBool,
    /// A savepoint is there: the next one takes its place.
    saved: AtomicBool,
    in_transaction: AtomicBool,
}

/// The process's connections.
pub struct Pool {
    connections: deadpool_postgres::Pool,
    /// Whatever is asked of them is undone (`SHADOW`).
    pretend: bool,
}

pub fn pool(url: &str, connections: usize, pretend: bool) -> Result<Pool> {
    let mut config: tokio_postgres::Config = url.parse()?;
    // Dates and hours in SQL must not depend on the database server's own zone.
    // Compiling a query (JIT) takes longer than any of ours takes to run.
    config.options("-c timezone=UTC -c jit=off -c plan_cache_mode=force_generic_plan");
    config.connect_timeout(Duration::from_secs(5)).keepalives_idle(Duration::from_secs(60));
    let manager = Manager::from_config(config, tls(), ManagerConfig { recycling_method: RecyclingMethod::Fast });
    let builder = deadpool_postgres::Pool::builder(manager).max_size(connections).runtime(Runtime::Tokio1);
    // The one used last is asked next: it has the plans of our queries, others would make them anew.
    let builder = builder.queue_mode(deadpool_postgres::QueueMode::Lifo);
    // Waiting longer than this helps nobody: refuse, and the app asks again.
    let waits = builder.wait_timeout(Some(Duration::from_secs(5))).create_timeout(Some(Duration::from_secs(8)));
    Ok(Pool { connections: waits.build().map_err(Error::internal)?, pretend })
}

impl Db {
    pub async fn open(pool: &Pool, usage: Arc<Usage>) -> Result<Self> {
        let db = Self {
            conn: Some(pool.connections.get().await?),
            pretend: pool.pretend,
            usage,
            begin: AtomicBool::new(false),
            savepoint: AtomicBool::new(false),
            saved: AtomicBool::new(false),
            in_transaction: AtomicBool::new(false),
        };
        if db.pretend {
            db.begin();
        }
        Ok(db)
    }

    fn conn(&self) -> &Object {
        self.conn.as_ref().unwrap_or_else(|| unreachable!("asked while let go (Cx::outside)"))
    }

    /// Gives the connection back while the request waits for something slow; nothing may be open.
    pub fn let_go(&mut self) {
        if self.pretend {
            return; // what was done so far would be gone
        }
        debug_assert!(!self.in_transaction.load(Relaxed));
        self.conn = None;
    }

    pub async fn take_again(&mut self, pool: &Pool) -> Result<()> {
        if self.conn.is_none() {
            self.conn = Some(pool.connections.get().await?);
        }
        Ok(())
    }

    pub async fn rows(&self, sql: &str, params: &[Param<'_>]) -> Result<Vec<Row>> {
        self.send(async {
            let statement = self.conn().prepare_cached(sql).await?;
            self.conn().query(&statement, params).await
        })
        .await
    }

    pub async fn opt(&self, sql: &str, params: &[Param<'_>]) -> Result<Option<Row>> {
        Ok(self.rows(sql, params).await?.into_iter().next())
    }

    /// Every row, as `T`.
    pub async fn all<T: Record>(&self, sql: &str, params: &[Param<'_>]) -> Result<Vec<T>> {
        self.rows(sql, params).await?.iter().map(T::read).collect()
    }

    /// The first row, as `T`.
    pub async fn first<T: Record>(&self, sql: &str, params: &[Param<'_>]) -> Result<Option<T>> {
        self.opt(sql, params).await?.as_ref().map(T::read).transpose()
    }

    pub async fn one(&self, sql: &str, params: &[Param<'_>]) -> Result<Row> {
        self.opt(sql, params).await?.ok_or_else(|| Error::internal(format!("no row for: {sql}")))
    }

    /// The first column of the first row.
    pub async fn value<T>(&self, sql: &str, params: &[Param<'_>]) -> Result<T>
    where
        T: for<'a> tokio_postgres::types::FromSql<'a>,
    {
        Ok(self.one(sql, params).await?.try_get(0)?)
    }

    /// The first column of every row.
    pub async fn column<T>(&self, sql: &str, params: &[Param<'_>]) -> Result<Vec<T>>
    where
        T: for<'a> tokio_postgres::types::FromSql<'a>,
    {
        self.rows(sql, params).await?.iter().map(|row| Ok(row.try_get(0)?)).collect()
    }

    /// Runs a change; returns how many rows it touched.
    pub async fn run(&self, sql: &str, params: &[Param<'_>]) -> Result<u64> {
        self.send(async {
            let statement = self.conn().prepare_cached(sql).await?;
            self.conn().execute(&statement, params).await
        })
        .await
    }

    /// Several statements, without parameters: a migration.
    pub async fn script(&self, sql: &str) -> Result<()> {
        self.send(self.conn().batch_execute(sql)).await
    }

    /// From here to [`Db::commit`] is all or nothing: dropped before it, everything is undone.
    pub fn begin(&self) {
        if !self.in_transaction.swap(true, Relaxed) {
            self.begin.store(true, Relaxed);
        }
    }

    pub async fn commit(&self) -> Result<()> {
        self.end("COMMIT").await
    }

    pub async fn rollback(&self) -> Result<()> {
        self.end("ROLLBACK").await
    }

    async fn end(&self, how: &str) -> Result<()> {
        if self.pretend {
            return Ok(()); // undone when dropped
        }
        let never_began = self.begin.swap(false, Relaxed);
        self.savepoint.store(false, Relaxed);
        self.saved.store(false, Relaxed);
        if self.in_transaction.swap(false, Relaxed) && !never_began {
            self.send(self.conn().batch_execute(how)).await?;
        }
        Ok(())
    }

    /// A place to come back to when a change is refused, inside a transaction. There is one: a
    /// new one takes the place of the last.
    pub fn savepoint(&self) {
        self.savepoint.store(true, Relaxed);
    }

    pub async fn back_to_savepoint(&self) -> Result<()> {
        // Still only asked for: nothing has been done since.
        if self.savepoint.swap(false, Relaxed) {
            return Ok(());
        }
        self.send(self.conn().batch_execute("ROLLBACK TO SAVEPOINT here")).await
    }

    async fn send<T>(&self, query: impl Future<Output = Result<T, tokio_postgres::Error>>) -> Result<T> {
        let started = Instant::now();
        self.usage.queries.fetch_add(1, Relaxed);
        if self.usage.waiting.fetch_add(1, Relaxed) == 0 {
            self.usage.trips.fetch_add(1, Relaxed);
        }
        let first = match (self.begin.swap(false, Relaxed), self.savepoint.swap(false, Relaxed)) {
            (false, false) => None,
            (true, false) => Some("BEGIN"),
            (true, true) => Some("BEGIN; SAVEPOINT here"),
            (false, true) if self.saved.load(Relaxed) => Some("RELEASE SAVEPOINT here; SAVEPOINT here"),
            (false, true) => Some("SAVEPOINT here"),
        };
        if first.is_some_and(|first| first.ends_with("here")) {
            self.saved.store(true, Relaxed);
        }
        let result = match first {
            Some(first) => {
                let (went, result) = tokio::join!(self.conn().batch_execute(first), query);
                went.and(result)
            }
            None => query.await,
        };
        if self.usage.waiting.fetch_sub(1, Relaxed) == 1 {
            self.usage.micros.fetch_add(started.elapsed().as_micros() as u64, Relaxed);
        }
        Ok(result?)
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        // Left in the middle (an error, a caller who went away): undone before anyone else gets
        // the connection.
        let open = self.in_transaction.load(Relaxed) && !self.begin.load(Relaxed);
        if let (true, Some(conn)) = (open, self.conn.take()) {
            tokio::spawn(async move {
                if conn.batch_execute("ROLLBACK").await.is_err() {
                    drop(Object::take(conn));
                }
            });
        }
    }
}

/// Encrypted, as the Python app's connection is. Supabase's pooler signs its certificate itself,
/// so it can't be checked against the public authorities (docs/rust/architecture.md, «Open»).
fn tls() -> tokio_postgres_rustls::MakeRustlsConnect {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap_or_else(|_| unreachable!("the provider supports TLS 1.2 and 1.3"))
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    tokio_postgres_rustls::MakeRustlsConnect::new(config)
}

#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, signature, known)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, signature, known)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use crate::{Error, Result};

    #[tokio::test]
    async fn the_failure_written_first_is_the_answer_however_late_it_comes() {
        let late = async {
            tokio::task::yield_now().await;
            Err::<(), _>(Error::missing("deck_not_found", "No such deck"))
        };
        let early = async { Err::<(), _>(Error::missing("group_not_found", "No such group")) };
        let result: Result<((), ())> = together!(late, early);
        assert!(format!("{:?}", result.unwrap_err()).contains("deck_not_found"));
    }
}
