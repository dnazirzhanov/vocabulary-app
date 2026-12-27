//! Which words to spell, and how well each is spelled (ADR 0026, 0056, 0064). A short ladder per
//! word, apart from FSRS: a miss puts a word on the bottom rung; right when due, it climbs.

use crate::days::{day_start, plus, study_day};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

pub const BOTTOM: i16 = 0;
pub const KNOWN: i16 = 3;
/// Days until a word on each rung is due again.
const WAIT_DAYS: [i64; 4] = [1, 3, 7, 21];
pub const DEFAULT_SIZE: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The main button: due words, then today's not spelled yet, then older ones never spelled.
    #[default]
    Mix,
    Today,
    Hard,
    Random,
    /// The whole deck, met or not.
    All,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spelled {
    pub rung: i16,
    pub due_at: Timestamp,
    pub last_spelled_at: Timestamp,
}

/// A word's place after a first try at `now`; `right` is false for a miss or a hinted answer.
pub fn after(before: Option<&Spelled>, right: bool, now: Timestamp, zone: &TimeZone) -> Spelled {
    if let Some(before) = before
        && right
        && before.due_at > now
    {
        // Not due yet: climbing takes separate days.
        return Spelled { last_spelled_at: now, ..*before };
    }
    let rung = match (right, before) {
        (false, _) => BOTTOM,
        (true, None) => 1,
        (true, Some(before)) => (before.rung + 1).min(KNOWN),
    };
    let due_at = day_start(plus(study_day(now, zone), WAIT_DAYS[rung as usize]), zone);
    Spelled { rung, due_at, last_spelled_at: now }
}

/// What a learner has to spell from in one deck.
#[derive(Debug, Default)]
pub struct Words {
    /// Words met, oldest first.
    pub met: Vec<String>,
    /// Today's new words, in the order learned.
    pub today: Vec<String>,
    pub ladder: HashMap<String, Spelled>,
    /// The ladder's words as the database gave them: ties keep this order.
    pub ladder_order: Vec<String>,
    pub today_start: Timestamp,
    /// Every word of the deck, in its order.
    pub deck: Vec<String>,
}

impl Words {
    fn due(&self, now: Timestamp) -> Vec<&String> {
        let mut due: Vec<_> = self
            .ladder_order
            .iter()
            .filter(|word| self.ladder[*word].rung < KNOWN && self.ladder[*word].due_at <= now)
            .collect();
        due.sort_by_key(|word| (self.ladder[*word].rung, self.ladder[*word].due_at));
        due
    }

    /// Never spelled: today's, the ones just learned first, then older ones, latest met first.
    fn fresh(&self) -> Vec<&String> {
        let today: HashSet<&String> = self.today.iter().collect();
        let unspelled = |word: &&String| !self.ladder.contains_key(*word);
        let older = self.met.iter().rev().filter(|word| !today.contains(word));
        self.today.iter().rev().chain(older).filter(unspelled).collect()
    }

    fn spelled_today(&self, word: &str) -> bool {
        self.ladder.get(word).is_some_and(|spelled| spelled.last_spelled_at >= self.today_start)
    }

    pub fn pick(&self, mode: Mode, size: usize, now: Timestamp, rng: &mut impl Rng) -> Vec<String> {
        let mut chosen: Vec<&String> = match mode {
            Mode::Mix => self.due(now).into_iter().chain(self.fresh()).collect(),
            Mode::All => {
                let mut all: Vec<_> = self.deck.iter().collect();
                all.sort_by_key(|word| {
                    let known = self.ladder.get(*word).is_some_and(|s| s.rung == KNOWN);
                    (known, self.spelled_today(word))
                });
                all
            }
            Mode::Today => {
                let mut today: Vec<_> = self.today.iter().collect();
                today.sort_by_key(|word| self.spelled_today(word));
                today
            }
            Mode::Hard => {
                let mut hard: Vec<_> =
                    self.ladder_order.iter().filter(|word| self.ladder[*word].rung == BOTTOM).collect();
                hard.sort_by_key(|word| self.ladder[*word].due_at);
                hard
            }
            Mode::Random => {
                // Weighted, without repeats (Efraimidis–Spirakis): the highest u^(1/w) wins.
                let mut drawn: Vec<_> = self
                    .met
                    .iter()
                    .map(|word| {
                        let weight = match self.ladder.get(word).map(|s| s.rung) {
                            None => 3.0,
                            Some(KNOWN) => 0.25,
                            Some(_) => 1.5,
                        };
                        let luck: f64 = rng.random::<f64>().powf(1.0 / weight);
                        (Reverse((luck * 1e15) as i64), word)
                    })
                    .collect();
                drawn.sort();
                drawn.into_iter().map(|(_, word)| word).collect()
            }
        };
        chosen.truncate(size);
        chosen.into_iter().cloned().collect()
    }

    pub fn overview(&self, now: Timestamp) -> Overview {
        let fresh: HashSet<&String> = self.fresh().into_iter().collect();
        let due = self.due(now).len();
        let on = |rung| self.ladder.values().filter(|spelled| spelled.rung == rung).count();
        Overview {
            ready: (due + fresh.len()).min(DEFAULT_SIZE),
            due,
            today: self.today.len(),
            today_left: self.today.iter().filter(|word| fresh.contains(word)).count(),
            hard: on(BOTTOM),
            known: on(KNOWN),
            met: self.met.len(),
            words: self.deck.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Overview {
    pub ready: usize,
    pub due: usize,
    pub today: usize,
    pub today_left: usize,
    pub hard: usize,
    pub known: usize,
    pub met: usize,
    pub words: usize,
}
