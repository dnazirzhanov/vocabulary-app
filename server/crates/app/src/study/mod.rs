//! Studying: the shelf of decks, lessons, answers, spelling, pace and progress.

pub mod answer;
pub mod device;
pub mod lesson;
pub mod pace;
mod pack;
pub mod progress;
pub mod shelf;
pub mod spelling;
pub mod words;

use axum::Router;
use slovar_kit::App;

pub fn routes() -> Router<App> {
    Router::new()
        .merge(lesson::routes())
        .merge(pace::routes())
        .merge(pack::routes())
        .merge(progress::routes())
        .merge(words::routes())
}
