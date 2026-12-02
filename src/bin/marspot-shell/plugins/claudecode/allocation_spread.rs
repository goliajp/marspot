//! The worker's half of moving panes off the wrong kind of room: which
//! panes are on it and what moving each is worth (`level2::value`),
//! from the same input the pane plan reads.  Worked out when the panes
//! on the wrong room change, or a minute after the last time, and a
//! line, with every number, for each pane whose target or whose answer
//! (worth making or not) changed.
//! The main thread makes the moves (`room_spread`).

use marspot_term::id_hash::IdMap;

use marspot_agent::sched::level2::Input;
use marspot_agent::sched::level2::value::{self, Valued};

/// At most this often with the same panes on the wrong room, seconds.
const EVERY_S: i64 = 60;

#[derive(Debug, Default)]
pub(super) struct Spread {
    at: i64,
    key: Vec<(u64, u8)>,
    moves: Vec<Valued>,
    /// This scan reached the valuation: what it holds is current.
    fresh: bool,
    said: IdMap<u64, String>,
}

impl Spread {
    /// A scan starts: until it values the panes, nothing is handed over.
    pub(super) fn begin(&mut self) {
        self.fresh = false;
    }

    /// The moves for the main thread, best first.
    pub(super) fn moves(&self) -> Vec<Valued> {
        if self.fresh { self.moves.clone() } else { Vec::new() }
    }

    pub(super) fn scan(&mut self, input: &Input, now: i64) -> Vec<(&'static str, String)> {
        self.fresh = true;
        let flagged = value::flagged(input);
        let key: Vec<(u64, u8)> = flagged.iter().map(|(i, _, _)| (input.panes[*i].sid, input.panes[*i].on)).collect();
        if key == self.key && now - self.at < EVERY_S {
            return Vec::new();
        }
        (self.key, self.at) = (key, now);
        self.moves = value::best(input, &flagged);
        let moves = &self.moves;
        self.said.retain(|sid, _| moves.iter().any(|v| v.sid == *sid));
        let mut log = Vec::new();
        for v in &self.moves {
            // the same target, worth making or not, is the same decision
            let decision = format!("{}|{}", v.to, v.value > 0.0);
            if self.said.get(&v.sid) != Some(&decision) {
                self.said.insert(v.sid, decision);
                log.push(("sched.spread", v.line()));
            }
        }
        log
    }
}
