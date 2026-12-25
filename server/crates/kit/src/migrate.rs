//! Changes to the database's shape: `server/migrations/NNNN_what.sql`, each applied once, in order,
//! in a transaction of its own. They only go forward, and each works with the version of the server
//! already running, which goes on while they are applied (docs/rust/cutover.md).

use crate::db::Db;
use crate::error::{Error, Result};
use crate::log;

pub struct Migration {
    pub number: i32,
    pub name: &'static str,
    pub sql: &'static str,
}

impl Migration {
    /// `0001_baseline.sql` and what is in it.
    pub fn read(file: &'static str, sql: &'static str) -> Option<Self> {
        let (number, name) = file.strip_suffix(".sql")?.split_once('_')?;
        Some(Self { number: number.parse().ok()?, name, sql })
    }
}

/// Where the Python app's own migrations end: such a database has the first of these already.
const ALEMBIC_HEAD: &str = "a7b9c1d3e568";
/// Any number, the same for everyone who migrates.
const LOCK: i64 = 7_301_994;

/// Applies what is missing; returns how many. Two servers starting together take turns.
pub async fn migrate(db: &Db, all: &[Migration]) -> Result<usize> {
    db.value::<bool>("SELECT pg_advisory_lock($1) IS NOT NULL", &[&LOCK]).await?;
    let applied = apply(db, all).await;
    let unlocked = db.value::<bool>("SELECT pg_advisory_unlock($1)", &[&LOCK]).await;
    let applied = applied?;
    unlocked?;
    Ok(applied)
}

async fn apply(db: &Db, all: &[Migration]) -> Result<usize> {
    db.script(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            number int PRIMARY KEY, name text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now());
        ALTER TABLE schema_migrations ENABLE ROW LEVEL SECURITY",
    )
    .await?;
    const KEEP: &str = "INSERT INTO schema_migrations (number, name) VALUES ($1, $2)";
    let mut done: Vec<i32> = db.column("SELECT number FROM schema_migrations", &[]).await?;
    if done.is_empty()
        && let Some(first) = all.first()
        && db.value("SELECT to_regclass('alembic_version') IS NOT NULL", &[]).await?
    {
        let version: String = db.value("SELECT version_num FROM alembic_version", &[]).await?;
        if version != ALEMBIC_HEAD {
            return Err(Error::internal(format!("the database is at {version}: run `alembic upgrade head` first")));
        }
        db.run(KEEP, &[&first.number, &first.name]).await?;
        done.push(first.number);
    }
    let mut applied = 0;
    for migration in all.iter().filter(|migration| !done.contains(&migration.number)) {
        db.begin();
        // Waiting for a lock would hold up everyone's requests behind it: give up and be run again.
        db.script("SET LOCAL lock_timeout = '5s'").await?;
        db.script(migration.sql).await?;
        db.run(KEEP, &[&migration.number, &migration.name]).await?;
        db.commit().await?;
        log::info("migrated", &[("number", migration.number.into()), ("name", migration.name.into())]);
        applied += 1;
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::Migration;

    #[test]
    fn a_files_name_says_its_place() {
        let migration = Migration::read("0012_a_new_table.sql", "").unwrap();
        assert_eq!((migration.number, migration.name), (12, "a_new_table"));
        assert!(Migration::read("notes.md", "").is_none());
    }
}
