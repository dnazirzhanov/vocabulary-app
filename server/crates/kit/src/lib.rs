//! What every feature stands on. A feature never opens a connection, reads the clock, checks a
//! token or builds an error by hand: it asks for a [`Cx`] and gets all of it.

pub mod auth;
pub mod cx;
pub mod db;
pub mod error;
pub mod http;
pub mod input;
pub mod legacy;
pub mod limits;
pub mod log;
pub mod migrate;
pub mod settings;
pub mod state;
pub mod storage;
pub mod wire;

pub use cx::Cx;
pub use db::Db;
pub use error::{Error, Result};
pub use input::Body;
pub use settings::Settings;
pub use state::App;
/// For [`together!`].
pub use tokio;
pub use wire::At;
