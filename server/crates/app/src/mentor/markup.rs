//! DeepSeek sometimes writes a tool call into its answer as text, in its own markup (seen in the
//! live evals, 22 November 2026, about 1 answer in 5 after several tools):
//!
//! ```text
//! <｜｜DSML｜｜ calls>
//! <｜｜DSML｜｜ invoke name="show">
//! <｜｜DSML｜｜ parameter name="component" string="true">day</｜｜DSML｜｜ parameter>
//! </｜｜DSML｜｜ invoke>
//! </｜｜DSML｜｜ calls>
//! ```
//!
//! The learner must never see that. [`Guard`] lets the answer through as it streams and holds
//! everything from the first special token on; [`calls`] reads the tool calls out of what was held.

use serde_json::{Map, Value};

const MARK: &str = "<｜";

#[derive(Default)]
pub struct Guard {
    pub held: String,
    in_markup: bool,
}

impl Guard {
    /// The part of the answer so far that may be shown.
    pub fn feed(&mut self, text: &str) -> String {
        self.held += text;
        if self.in_markup {
            return String::new();
        }
        if let Some(at) = self.held.find(MARK) {
            self.in_markup = true;
            let markup = self.held.split_off(at);
            return std::mem::replace(&mut self.held, markup);
        }
        // A piece may end halfway through the mark: hold its «<» until the next one shows.
        let half = if self.held.ends_with('<') { self.held.split_off(self.held.len() - 1) } else { String::new() };
        std::mem::replace(&mut self.held, half)
    }

    /// At the end: a «<» that began nothing is shown; markup stays in `held`.
    pub fn end(&mut self) -> String {
        if self.in_markup { String::new() } else { std::mem::take(&mut self.held) }
    }
}

/// Each `<… NAME name="x" …>body</… NAME>`: its name, the rest of its opening tag, and its body.
fn elements<'a>(text: &'a str, element: &str) -> Vec<(&'a str, &'a str, &'a str)> {
    let open = format!("{element} name=\"");
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(&open) {
        rest = &rest[at + open.len()..];
        let Some((name, after)) = rest.split_once('"') else { break };
        let Some((attributes, after)) = after.split_once('>') else { break };
        let closes = |(at, _): &(usize, &str)| {
            after[*at..].split_once('>').is_some_and(|(tag, _)| tag.trim_end().ends_with(element))
        };
        let Some((end, _)) = after.match_indices("</").find(closes) else { break };
        found.push((name.trim(), attributes, &after[..end]));
        rest = &after[end..];
    }
    found
}

/// The tool calls written in the markup, with their arguments.
pub fn calls(markup: &str) -> Vec<(String, Map<String, Value>)> {
    let value = |attributes: &str, body: &str| {
        let plain = attributes.contains("string=\"false\"").then(|| serde_json::from_str(body).ok()).flatten();
        plain.unwrap_or_else(|| Value::from(body))
    };
    let arguments = |body| {
        elements(body, "parameter").into_iter().map(|(name, rest, body)| (name.to_owned(), value(rest, body))).collect()
    };
    elements(markup, "invoke").into_iter().map(|(name, _, body)| (name.to_owned(), arguments(body))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WRITTEN: &str = "<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"show\">
        <｜｜DSML｜｜ parameter name=\"component\" string=\"true\">day</｜｜DSML｜｜ parameter>
        <｜｜DSML｜｜ parameter name=\"options\" string=\"false\">[\"a\", 2]</｜｜DSML｜｜ parameter>
        </｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>";

    #[test]
    fn markup_is_never_shown_however_it_is_cut() {
        for size in 1..12 {
            let mut guard = Guard::default();
            let text: Vec<char> = format!("Here: 2 < 3. {WRITTEN}").chars().collect();
            let mut shown: String = text.chunks(size).map(|piece| guard.feed(&String::from_iter(piece))).collect();
            shown += &guard.end();
            assert_eq!(shown, "Here: 2 < 3. ");
            assert_eq!(guard.held, WRITTEN);
        }
        let mut guard = Guard::default();
        assert_eq!(guard.feed("a <") + &guard.end(), "a <");
    }

    #[test]
    fn calls_are_read_out_of_it() {
        let found = calls(WRITTEN);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "show");
        assert_eq!(Value::Object(found[0].1.clone()), json!({"component": "day", "options": ["a", 2]}));
        assert!(calls("<｜end｜>").is_empty());
    }
}
