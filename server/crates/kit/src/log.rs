//! One JSON line per event on stdout. Never bodies, headers, words or answers.

use jiff::Timestamp;
use serde_json::{Map, Value};
use std::io::Write;

pub fn info(message: &str, fields: &[(&str, Value)]) {
    line("INFO", message, fields);
}

pub fn warn(message: &str, fields: &[(&str, Value)]) {
    line("WARNING", message, fields);
}

pub fn error(message: &str, fields: &[(&str, Value)]) {
    line("ERROR", message, fields);
}

fn line(level: &str, message: &str, fields: &[(&str, Value)]) {
    let mut entry = Map::new();
    entry.insert("ts".into(), Timestamp::now().to_string().into());
    entry.insert("level".into(), level.into());
    entry.insert("message".into(), message.into());
    entry.extend(fields.iter().map(|(key, value)| ((*key).to_owned(), value.clone())));
    // A closed stdout must not stop the server.
    let _ = writeln!(std::io::stdout().lock(), "{}", Value::Object(entry));
}
