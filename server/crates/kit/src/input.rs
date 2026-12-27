//! What comes in, checked as it is read: a handler never sees a value outside its limits.
//! A wrong one answers 422 `invalid_request`, naming the field.

use crate::error::Error;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use bytes::Bytes;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use std::ops::Deref;

/// A JSON body.
pub struct Body<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Error;

    async fn from_request(request: Request, state: &S) -> Result<Self, Error> {
        let bytes = Bytes::from_request(request, state)
            .await
            .map_err(|_| Error::new(413, "too_large", "The request is too large"))?;
        parse(&bytes).map(Self)
    }
}

pub fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let value = serde_path_to_error::deserialize(&mut reader).map_err(|error| {
        let path = error.path().to_string();
        let inner = error.into_inner().to_string();
        // «missing field `title`» names it in the message, not in the path.
        let named =
            inner.split('`').nth(1).filter(|_| inner.starts_with("missing") || inner.starts_with("unknown field"));
        refused(&[path.as_str(), named.unwrap_or("")])
    })?;
    reader.end().map_err(|_| refused(&[]))?;
    Ok(value)
}

fn refused(path: &[&str]) -> Error {
    let named: Vec<&str> = path.iter().copied().filter(|part| !part.is_empty() && *part != ".").collect();
    if named.is_empty() {
        return Error::invalid("invalid_request", "Invalid request");
    }
    Error::invalid("invalid_request", format!("Invalid fields: {}", named.join(".")))
}

/// Query parameters.
pub struct Query<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Query<T> {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Error> {
        axum::extract::Query::try_from_uri(&parts.uri).map(|query| Self(query.0)).map_err(|_| refused(&[]))
    }
}

/// Path parameters.
pub struct Path<T>(pub T);

impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for Path<T> {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Error> {
        let path = axum::extract::Path::<T>::from_request_parts(parts, state).await;
        path.map(|path| Self(path.0)).map_err(|_| refused(&[]))
    }
}

/// Text without the spaces around it, `MIN` to `MAX` characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Text<const MIN: usize, const MAX: usize>(String);

impl<const MIN: usize, const MAX: usize> Text<MIN, MAX> {
    pub fn into_inner(self) -> String {
        self.0
    }

    /// Text of our own, made to fit.
    pub fn cut(text: &str) -> Self {
        Self(text.trim().chars().take(MAX).collect())
    }
}

impl<const MIN: usize, const MAX: usize> Default for Text<MIN, MAX> {
    fn default() -> Self {
        Self(String::new())
    }
}

impl<const MIN: usize, const MAX: usize> Deref for Text<MIN, MAX> {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl<'de, const MIN: usize, const MAX: usize> Deserialize<'de> for Text<MIN, MAX> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        let text = text.trim();
        // PostgreSQL text can't hold a zero byte.
        if !(MIN..=MAX).contains(&text.chars().count()) || text.contains('\0') {
            return Err(D::Error::custom(format!("{MIN} to {MAX} characters")));
        }
        Ok(Self(text.to_owned()))
    }
}

/// A whole number from `LOW` to `HIGH`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Int<const LOW: i64, const HIGH: i64>(pub i64);

impl<'de, const LOW: i64, const HIGH: i64> Deserialize<'de> for Int<LOW, HIGH> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let value = i64::deserialize(from)?;
        if !(LOW..=HIGH).contains(&value) {
            return Err(D::Error::custom(format!("{LOW} to {HIGH}")));
        }
        Ok(Self(value))
    }
}

/// `null` sent on purpose, told apart from a field left out: `Option<Option<T>>` with
/// `#[serde(default, deserialize_with = "sent")]`.
pub fn sent<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(from).map(Some)
}
