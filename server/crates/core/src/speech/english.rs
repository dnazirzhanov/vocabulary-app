//! The part of speech and the dictionary form of each English word in a text.
//!
//! What spaCy's small model knows, distilled into files read in place (tools/english/train.py says
//! how): nothing is loaded, so nothing is held in memory but what a text touches.

static LEXICON: &str = include_str!("../../data/english/lexicon.tsv");
static IRREGULAR: &str = include_str!("../../data/english/irregular.tsv");
static WEIGHTS: &[u8] = include_bytes!("../../data/english/tagger.bin");
const KINDS: usize = 9;
const BUCKETS: u64 = 1 << 15;

/// The tagger's kinds, in the order of its weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Other,
    Name,
    Noun,
    Plural,
    Verb,
    VerbForm,
    Adjective,
    Compared,
    Adverb,
}

const ORDER: [(Kind, char); KINDS] = [
    (Kind::Other, 'o'),
    (Kind::Name, 'p'),
    (Kind::Noun, 'n'),
    (Kind::Plural, 'N'),
    (Kind::Verb, 'v'),
    (Kind::VerbForm, 'V'),
    (Kind::Adjective, 'a'),
    (Kind::Compared, 'A'),
    (Kind::Adverb, 'r'),
];

/// A part of speech that carries meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Noun,
    Verb,
    Adjective,
    Adverb,
}

impl Part {
    pub(super) fn letter(self) -> char {
        match self {
            Self::Noun => 'n',
            Self::Verb => 'v',
            Self::Adjective => 'a',
            Self::Adverb => 'r',
        }
    }
}

/// A content word of a text.
#[derive(Clone, Debug)]
pub struct Content<'a> {
    pub text: &'a str,
    pub lemma: String,
    pub part: Part,
}

/// The rest of the line that starts with `key` and a tab, in a file sorted by key.
fn line(file: &'static str, key: &str) -> Option<&'static str> {
    let (mut low, mut high) = (0, file.len());
    while low < high {
        let middle = file.floor_char_boundary((low + high) / 2);
        let start = file[..middle].rfind('\n').map_or(0, |at| at + 1);
        let end = file[start..].find('\n').map_or(file.len(), |at| start + at);
        let (found, rest) = file[start..end].split_once('\t')?;
        match found.as_bytes().cmp(key.as_bytes()) {
            std::cmp::Ordering::Equal => return Some(rest),
            std::cmp::Ordering::Less => low = end + 1,
            std::cmp::Ordering::Greater => high = start,
        }
    }
    None
}

/// Which parts of speech a word can be in its dictionary form, and its levels.
pub(super) fn known(word: &str) -> Option<(&'static str, &'static str)> {
    line(LEXICON, word)?.split_once('\t')
}

fn irregular(word: &str, part: Part) -> Option<&'static str> {
    line(IRREGULAR, &format!("{word}/{}", part.letter()))
}

/// Words, with contracted ends apart («do», «n't»), numbers, and single signs.
fn tokens(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let letters = |text: &str| text.bytes().take_while(u8::is_ascii_alphabetic).count();
        let mut length = letters(rest);
        if length > 0 {
            if let Some(after) = rest[length..].strip_prefix(['\'', '’'])
                && letters(after) > 0
            {
                length = rest.len() - after.len() + letters(after);
            }
            let word = &rest[..length];
            match contracted(word) {
                Some(at) => found.extend([&word[..at], &word[at..]]),
                None => found.push(word),
            }
        } else if first.is_ascii_digit() {
            length = rest.bytes().take_while(u8::is_ascii_digit).count();
            found.push(&rest[..length]);
        } else {
            length = first.len_utf8();
            if !first.is_whitespace() {
                found.push(&rest[..length]);
            }
        }
        rest = &rest[length..];
    }
    found
}

/// Where a contracted end begins.
fn contracted(word: &str) -> Option<usize> {
    let mark = word.find(['\'', '’'])?;
    let end = word[mark..].trim_start_matches(['\'', '’']).to_ascii_lowercase();
    match end.as_str() {
        "t" if mark > 1 && word[..mark].ends_with(['n', 'N']) => Some(mark - 1),
        "s" | "m" | "re" | "ve" | "ll" | "d" => Some(mark),
        _ => None,
    }
}

fn bucket(feature: &str) -> usize {
    let mix = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
    let hash = feature.bytes().fold(0xCBF2_9CE4_8422_2325, mix);
    ((hash ^ (hash >> 32)) % BUCKETS) as usize
}

/// What a word can be, as the tagger was taught to see it: an irregular form as its capital.
fn hint(word: &str) -> Option<String> {
    let mut kinds: Vec<char> = known(word).map(|(kinds, _)| kinds.chars().collect()).unwrap_or_default();
    for part in [Part::Noun, Part::Verb, Part::Adjective, Part::Adverb] {
        if irregular(word, part).is_some() {
            kinds.push(part.letter().to_ascii_uppercase());
        }
    }
    kinds.sort_unstable();
    (!kinds.is_empty()).then(|| kinds.into_iter().collect())
}

fn kinds(word: &str) -> String {
    let inflected = |end: &&str| Some(format!("{end}{}", hint(word.strip_suffix(*end)?)?));
    hint(word)
        .or_else(|| ["s", "ed", "ing", "er", "ly", "d"].iter().find_map(inflected))
        .unwrap_or_else(|| "?".to_owned())
}

fn end(word: &str, letters: usize) -> &str {
    let start = word.char_indices().rev().nth(letters - 1).map_or(0, |(at, _)| at);
    &word[start..]
}

fn tag(words: &[&str]) -> Vec<Kind> {
    let low: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    let can: Vec<String> = low.iter().map(|word| kinds(word)).collect();
    let at = |place: isize| match usize::try_from(place) {
        Err(_) => "^",
        Ok(place) => low.get(place).map_or("$", String::as_str),
    };
    let (mut one, mut two) = ('^', '^');
    let choose = |i: usize| {
        let (w, n) = (low[i].as_str(), i as isize);
        let shape = if words[i].starts_with(char::is_uppercase) { 'X' } else { 'x' };
        let first = u8::from(i == 0 || matches!(words[i - 1], "." | "!" | "?"));
        let (kind, next_kind) = (&can[i], can.get(i + 1).map_or("?", String::as_str));
        let (before, after) = (at(n - 1), at(n + 1));
        let features = [
            format!("w{w}"),
            format!("s{}", end(w, 3)),
            format!("t{}", end(w, 2)),
            format!("c{shape}{first}"),
            format!("k{kind}"),
            format!("1{one}"),
            format!("2{two}{one}"),
            format!("p{before}"),
            format!("q{}", at(n - 2)),
            format!("n{after}"),
            format!("m{}", at(n + 2)),
            format!("e{}", end(after, 3)),
            format!("1w{one}{w}"),
            format!("pk{before}|{kind}"),
            format!("kn{kind}|{next_kind}"),
            format!("1k{one}{kind}"),
            format!("1s{one}{}", end(w, 3)),
            format!("nw{w}|{after}"),
        ];
        let mut scores = [0_i32; KINDS];
        for feature in &features {
            let row = bucket(feature) * KINDS;
            for (score, weight) in scores.iter_mut().zip(&WEIGHTS[row..row + KINDS]) {
                *score += i32::from(weight.cast_signed());
            }
        }
        // The first of the best, as it was taught.
        let best = (0..KINDS).rev().max_by_key(|kind| scores[*kind]).unwrap_or(0);
        (two, one) = (one, ORDER[best].1);
        ORDER[best].0
    };
    (0..words.len()).map(choose).collect()
}

/// Endings and what they stood for, the longest-standing guess last.
fn rules(part: Part) -> &'static [(&'static str, &'static str)] {
    match part {
        Part::Noun => &[
            ("s", ""),
            ("ses", "s"),
            ("ves", "f"),
            ("xes", "x"),
            ("zes", "z"),
            ("ches", "ch"),
            ("shes", "sh"),
            ("men", "man"),
            ("ies", "y"),
        ],
        Part::Verb => {
            &[("s", ""), ("ies", "y"), ("es", "e"), ("es", ""), ("ed", "e"), ("ed", ""), ("ing", "e"), ("ing", "")]
        }
        Part::Adjective => &[("er", ""), ("est", ""), ("er", "e"), ("est", "e")],
        Part::Adverb => &[],
    }
}

/// The dictionary form of an inflected word: an irregular one, a known one, or by the endings.
fn lemma(word: &str, part: Part) -> String {
    if let Some(forms) = irregular(word, part) {
        return forms.split(' ').next_back().unwrap_or(word).to_owned();
    }
    let is_known = |form: &String| known(form).is_some_and(|(kinds, _)| kinds.contains(part.letter()));
    let formed = rules(part).iter().filter_map(|(old, new)| Some(format!("{}{new}", word.strip_suffix(old)?)));
    let mut forms: Vec<String> = formed.filter(|form| !form.is_empty()).collect();
    if let Some(at) = forms.iter().rposition(is_known) {
        return forms.swap_remove(at);
    }
    forms.into_iter().next().unwrap_or_else(|| word.to_owned())
}

/// The words of a text that carry meaning: nouns, verbs, adjectives and adverbs; no names.
pub fn content(text: &str) -> Vec<Content<'_>> {
    let words = tokens(text);
    let kinds = tag(&words);
    let kept = words.into_iter().zip(kinds).filter(|(word, _)| {
        word.len() > 1 && word.bytes().all(|b| b.is_ascii_alphabetic()) && !super::is_filler(word) && !is_helper(word)
    });
    kept.filter_map(|(text, kind)| {
        let (part, inflected) = match kind {
            Kind::Other | Kind::Name => return None,
            Kind::Noun => (Part::Noun, false),
            Kind::Plural => (Part::Noun, true),
            Kind::Verb => (Part::Verb, false),
            Kind::VerbForm => (Part::Verb, true),
            Kind::Adjective => (Part::Adjective, false),
            Kind::Compared => (Part::Adjective, true),
            Kind::Adverb => (Part::Adverb, false),
        };
        let word = text.to_lowercase();
        let lemma = if inflected { lemma(&word, part) } else { word };
        Some(Content { text, lemma, part })
    })
    .collect()
}

/// Never content, whatever the words around them suggest.
const HELPERS: &str = " the a an i you he she it we they me him her us them my your his its our their this that these \
    those and or but if because of to in on at by for from with as than not no is are was were am be been being can \
    could will would shall should may might must ";

fn is_helper(word: &str) -> bool {
    HELPERS.contains(&format!(" {} ", word.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_into_words_signs_and_contracted_ends() {
        let cut = tokens("I don't, it’s 7:30 o'clock. Café");
        assert_eq!(cut, ["I", "do", "n't", ",", "it", "’s", "7", ":", "30", "o'clock", ".", "Caf", "é"]);
    }

    #[test]
    fn words_get_their_dictionary_forms() {
        let text = "My children watched the cities, and then she wrote three letters to happier friends.";
        let lemmas: Vec<String> = content(text).into_iter().map(|word| word.lemma).collect();
        for lemma in ["child", "watch", "city", "write", "letter", "happy", "friend"] {
            assert!(lemmas.iter().any(|found| found == lemma), "{lemma} in {lemmas:?}");
        }
    }

    #[test]
    fn every_line_is_found() {
        for file in [LEXICON, IRREGULAR] {
            for wanted in file.lines().step_by(37) {
                let (key, rest) = wanted.split_once('\t').unwrap();
                assert_eq!(line(file, key), Some(rest), "{key}");
            }
        }
        assert_eq!(line(LEXICON, "zyxlotan"), None);
    }
}
