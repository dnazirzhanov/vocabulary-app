//! What a language model says of an answer's words, kept only where the transcript supports it: a
//! quote that was not said is dropped, so the model can't invent evidence.

use serde::Serialize;
use serde_json::Value;

/// Each misused word costs this much of the vocabulary score, up to the cap.
const PENALTY: (f64, f64) = (3.0, 15.0);

#[derive(Debug, Default, Serialize)]
pub struct Evidence {
    pub misused: Vec<Misused>,
    pub overused: Vec<Overused>,
    pub strong: Vec<Strong>,
}

#[derive(Debug, Serialize)]
pub struct Misused {
    pub quote: String,
    pub better: String,
    pub why: String,
}

#[derive(Debug, Serialize)]
pub struct Overused {
    pub quote: String,
    pub alternatives: Vec<String>,
    pub why: String,
}

#[derive(Debug, Serialize)]
pub struct Strong {
    pub quote: String,
    pub why: String,
}

impl Evidence {
    pub fn penalty(&self) -> f64 {
        (PENALTY.0 * self.misused.len() as f64).min(PENALTY.1)
    }

    /// Well-formed items that quote the transcript; anything else the model said is left out.
    pub fn read(said: &Value, transcript: &str) -> Self {
        let transcript = transcript.to_lowercase();
        let items = |key: &str| said.get(key).and_then(Value::as_array).into_iter().flatten();
        let text =
            |item: &Value, key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
        let misused = items("misused").filter_map(|item| {
            let (quote, better) = (text(item, "quote"), text(item, "better"));
            let kept = times(&quote, &transcript) > 0 && !better.is_empty();
            (kept && better.to_lowercase() != quote.to_lowercase()).then(|| Misused {
                quote,
                better,
                why: text(item, "why"),
            })
        });
        let overused = items("overused").filter_map(|item| {
            let quote = text(item, "quote");
            let given = item.get("alternatives").and_then(Value::as_array).into_iter().flatten();
            let given = given.filter_map(Value::as_str).map(str::trim).filter(|word| !word.is_empty());
            let alternatives: Vec<String> = given.take(3).map(str::to_owned).collect();
            (times(&quote, &transcript) > 1 && !alternatives.is_empty()).then(|| Overused {
                quote,
                alternatives,
                why: text(item, "why"),
            })
        });
        let strong = items("strong").filter_map(|item| {
            let quote = text(item, "quote");
            (times(&quote, &transcript) > 0).then(|| Strong { quote, why: text(item, "why") })
        });
        Self {
            misused: misused.take(5).collect(),
            overused: overused.take(3).collect(),
            strong: strong.take(3).collect(),
        }
    }
}

/// How often a quote is said, as whole words.
fn times(quote: &str, transcript: &str) -> usize {
    let quote = quote.to_lowercase();
    if quote.is_empty() {
        return 0;
    }
    let inside = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let whole = |(at, found): &(usize, &str)| {
        !inside(transcript[..*at].chars().next_back()) && !inside(transcript[at + found.len()..].chars().next())
    };
    transcript.match_indices(&quote).filter(whole).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAID: &str = "I made a photo of the sea. The sea was good and the food was good and the hotel was good.";

    #[test]
    fn evidence_must_quote_what_was_said() {
        let found = Evidence::read(
            &json!({
                "misused": [
                    {"quote": "made a photo", "better": "took a photo", "why": "We take photos."},
                    {"quote": "did a mistake", "better": "made a mistake", "why": "Never said."},
                    {"quote": "hot", "better": "warm", "why": "Only inside «hotel»."},
                ],
                "overused": [
                    {"quote": "good", "alternatives": ["calm", " ", "delicious", "cosy", "nice"], "why": ""},
                    {"quote": "sea", "alternatives": []},
                    {"quote": "hotel", "alternatives": ["inn"]},
                ],
                "strong": [{"quote": "breathtaking view", "why": "Never said."}],
            }),
            SAID,
        );
        assert_eq!(found.misused.len(), 1);
        assert_eq!(found.misused[0].quote, "made a photo");
        assert_eq!(found.overused.len(), 1);
        assert_eq!(found.overused[0].alternatives, ["calm", "delicious", "cosy"]);
        assert!(found.strong.is_empty());
        assert_eq!(found.penalty(), 3.0);
    }

    #[test]
    fn a_malformed_answer_is_no_evidence_and_the_penalty_has_a_cap() {
        for said in [json!("not an object"), json!({"misused": "nope", "overused": [1, null]})] {
            assert!(Evidence::read(&said, SAID).misused.is_empty());
        }
        let item = |n| json!({"quote": "sea", "better": format!("x{n}")});
        let many = Evidence::read(&json!({"misused": (0..9).map(item).collect::<Vec<_>>()}), SAID);
        assert_eq!(many.penalty(), 15.0);
    }
}
