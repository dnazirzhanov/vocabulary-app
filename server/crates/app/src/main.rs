//! Slovar's server and worker: one program.
//!
//! `slovar` serves the API and the web app; `slovar worker` does the slow work (speaking);
//! `slovar all` does both in one process, on one small machine.

// Until the coach and Speaking are here too: some of what they need already is.
#![allow(dead_code)]

mod account;
mod ai;
mod bank;
mod card_reports;
mod cleanup;
mod decks;
mod files;
mod groups;
mod internal;
mod locale;
mod me;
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

use slovar_kit::{App, Settings, log};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

#[global_allocator]
static MEMORY: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let started = Settings::load(Some(Path::new(".env"))).map(|settings| {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map(|runtime| {
            runtime.block_on(async {
                let app = App::new(settings).map_err(|error| error.to_string())?;
                serve(app).await.map_err(|error| error.to_string())
            })
        })
    });
    let failed = match started {
        Ok(Ok(Ok(()))) => return ExitCode::SUCCESS,
        Ok(Ok(Err(error))) | Err(error) => error,
        Ok(Err(error)) => error.to_string(),
    };
    log::error("the server can't run", &[("detail", failed.into())]);
    ExitCode::FAILURE
}

async fn serve(app: App) -> std::io::Result<()> {
    let port = app.settings().port;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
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
