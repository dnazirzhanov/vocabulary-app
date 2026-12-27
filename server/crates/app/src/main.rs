//! Slovar's server and worker: one program.
//!
//! `slovar` serves the API and the web app, and assesses recorded answers (`SPEAKING_AT_ONCE`);
//! `slovar release` prepares the database for this version: migrations, then content.

mod account;
mod ai;
mod bank;
mod card_reports;
mod cleanup;
mod content;
mod decks;
mod files;
mod groups;
mod internal;
mod locale;
mod me;
mod mentor;
mod promise;
mod push;
mod reading;
mod recording;
mod reports;
mod router;
mod schedule;
mod shadowing;
mod speaking;
mod study;
mod sync;
mod tasks;
mod testing;
mod voice;
mod writing;

use slovar_kit::migrate::{Migration, migrate};
use slovar_kit::{App, Settings, log};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

#[global_allocator]
static MEMORY: mimalloc::MiMalloc = mimalloc::MiMalloc;

static MIGRATIONS: include_dir::Dir<'_> = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../../migrations");

fn main() -> ExitCode {
    let release = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("release") => true,
        Some(other) => {
            log::error(
                "no such command: `slovar` serves, `slovar release` prepares the database",
                &[("asked", other.into())],
            );
            return ExitCode::FAILURE;
        }
    };
    match start(release) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error("stopped", &[("detail", error.into())]);
            ExitCode::FAILURE
        }
    }
}

fn start(release: bool) -> Result<(), String> {
    let settings = Settings::load(Some(Path::new(".env")))?;
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
    runtime.map_err(|error| error.to_string())?.block_on(async {
        let app = App::new(settings).map_err(|error| error.detail())?;
        if release {
            return prepare(&app).await.map_err(|error| error.detail());
        }
        serve(app).await.map_err(|error| error.to_string())
    })
}

/// Before a new version starts: the database's shape, then the content that comes with it.
async fn prepare(app: &App) -> slovar_kit::Result<()> {
    let files = MIGRATIONS
        .files()
        .filter_map(|file| Migration::read(file.path().file_name()?.to_str()?, file.contents_utf8()?));
    let mut migrations: Vec<Migration> = files.collect();
    migrations.sort_by_key(|migration| migration.number);
    let applied = migrate(&app.db().await?, &migrations).await?;
    log::info("the database is up to date", &[("applied", applied.into())]);
    content::load(app).await
}

async fn serve(app: App) -> std::io::Result<()> {
    let port = app.settings().port;
    // Both kinds of address: Fly's private network, where the shadow is, has only IPv6.
    let listener = match tokio::net::TcpListener::bind(("::", port)).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return Err(error),
        Err(_) => tokio::net::TcpListener::bind(("0.0.0.0", port)).await?,
    };
    log::info("listening", &[("port", listener.local_addr()?.port().into())]);
    let tidying = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3600)).await;
            tidying.limits.tidy();
        }
    });
    tokio::spawn(speaking::queue::keep_working(app.clone()));
    axum::serve(listener, router::router(app)).with_graceful_shutdown(asked_to_stop()).await
}

/// The host replaces the machine by asking first: requests under way are finished.
async fn asked_to_stop() {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut terminate) = signal(SignalKind::terminate()) else { return };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// People-facing text lives in `locale.rs` in all six languages, and nowhere else: one written
    /// where it is used is a text five languages don't have. Comments and tests may say anything.
    fn stray_text(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stray_text(&path, found);
                continue;
            }
            // `demo.rs` stands in for the model in development: it reads Russian, and says none.
            let apart = ["locale.rs", "mentor/demo.rs"].iter().any(|name| path.ends_with(name));
            if apart || path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (at, line) in text.lines().take_while(|line| !line.starts_with("#[cfg(test)]")).enumerate() {
                let code = line.split("//").next().unwrap_or_default();
                if code.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c)) {
                    found.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
                }
            }
        }
    }

    #[test]
    fn people_facing_text_is_in_locale_only() {
        let mut found = Vec::new();
        stray_text(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "{found:#?}");
    }
}
