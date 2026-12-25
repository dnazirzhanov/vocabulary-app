//! Every failure leaves the API as `{"error": {"code", "message"}}`, without internal details.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::borrow::Cow;
use std::fmt;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An expected failure (`status`, a stable `code` the web app knows, a message), or a surprise,
/// which is logged and told apart from nothing by the caller.
#[derive(Debug)]
pub struct Error {
    pub status: u16,
    pub code: Cow<'static, str>,
    pub message: Cow<'static, str>,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Error {
    pub fn new(status: u16, code: &'static str, message: impl Into<Cow<'static, str>>) -> Self {
        Self { status, code: code.into(), message: message.into(), source: None }
    }

    pub fn missing(code: &'static str, message: &'static str) -> Self {
        Self::new(404, code, message)
    }

    pub fn conflict(code: &'static str, message: impl Into<Cow<'static, str>>) -> Self {
        Self::new(409, code, message)
    }

    pub fn invalid(code: &'static str, message: impl Into<Cow<'static, str>>) -> Self {
        Self::new(422, code, message)
    }

    pub fn internal(source: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self {
            status: 500,
            code: "internal_error".into(),
            message: "Something went wrong. Please try again.".into(),
            source: Some(source.into()),
        }
    }

    /// The database refused a row that is already there: another request got in first.
    pub fn is_duplicate(&self) -> bool {
        self.db_code() == Some("23505")
    }

    pub fn is_foreign_key(&self) -> bool {
        self.db_code() == Some("23503")
    }

    fn db_code(&self) -> Option<&str> {
        let error = self.source.as_ref()?.downcast_ref::<tokio_postgres::Error>()?;
        error.code().map(tokio_postgres::error::SqlState::code)
    }

    pub fn detail(&self) -> String {
        let mut text = String::new();
        let mut next: Option<&dyn std::error::Error> = self.source.as_deref().map(|s| s as _);
        while let Some(error) = next {
            if !text.is_empty() {
                text.push_str(": ");
            }
            text.push_str(&error.to_string());
            next = error.source();
        }
        text
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.status, self.code, self.message)?;
        if self.source.is_some() { write!(f, " ({})", self.detail()) } else { Ok(()) }
    }
}

macro_rules! surprises {
    ($($kind:ty),*) => {$(
        impl From<$kind> for Error {
            fn from(error: $kind) -> Self {
                Self::internal(error)
            }
        }
    )*};
}
surprises!(
    tokio_postgres::Error,
    serde_json::Error,
    reqwest::Error,
    std::io::Error,
    tokio::task::JoinError,
    axum::http::header::InvalidHeaderValue
);

impl From<deadpool_postgres::PoolError> for Error {
    fn from(error: deadpool_postgres::PoolError) -> Self {
        match error {
            // Every connection is busy and stayed so: the web app tries again by itself.
            deadpool_postgres::PoolError::Timeout(_) => busy(),
            other => Self::internal(other),
        }
    }
}

pub fn busy() -> Error {
    Error::new(503, "server_busy", "Try again in a moment")
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        if self.source.is_some() {
            crate::log::error("unhandled error", &[("detail", self.detail().into())]);
        }
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = Json(json!({"error": {"code": self.code, "message": self.message}}));
        let mut response = (status, body).into_response();
        if self.status == 503 {
            response.headers_mut().insert("retry-after", axum::http::HeaderValue::from_static("2"));
        }
        response
    }
}
