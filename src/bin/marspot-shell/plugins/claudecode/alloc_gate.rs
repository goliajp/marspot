//! A `gate` fact in `alloc_events` each time the main thread's answer
//! about a pane's resting move changes: the move it stands for, the
//! veto that holds it (`-`: none, it goes) and what the gate read of the
//! pane to say so.  The state machine's reading of a pane is the main
//! thread's own and is in no other line, so without this a reader of
//! the log cannot tell why a decided move waited.
//!
//! Written on a change of the move, the veto or the pane's resting
//! state only, never once per pass, and once (`to=-`) when no move
//! stands for the pane any more.  Nothing in the shell reads it back.

use std::collections::HashMap;

use super::allocation_adapter::{class_word, events_dir};
use super::allocation_events::{Event, EventLog};
use super::rebalance::{Pane, Veto};
use super::*;
use crate::plugins::allocation::Class;

/// The kind of the line.
pub(super) const KIND: &str = "gate";

/// The event log the main thread appends to, and the gate's last answer
/// for each pane.
#[derive(Debug, Default)]
pub(super) struct Facts {
    log: Option<EventLog>,
    said: HashMap<u64, String>,
}

impl Facts {
    pub(super) fn log(&mut self) -> &mut EventLog {
        self.log.get_or_insert_with(|| EventLog::new(events_dir(&marspot::paths::state_root())))
    }

    /// Whether the answer `key` for `sid` (`None`: no move stands) is new.
    fn changed(&mut self, sid: u64, key: Option<String>) -> bool {
        match key {
            Some(k) => self.said.insert(sid, k.clone()).is_none_or(|w| w != k),
            None => self.said.remove(&sid).is_some(),
        }
    }

    /// Forget the panes that are gone.
    pub(super) fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.said.retain(|sid, _| keep(*sid));
    }
}

/// The move the gate answered about, and what it read.
pub(super) struct Answer<'a> {
    pub to: u8,
    pub why: &'a str,
    pub veto: Option<Veto>,
    /// What it read of the pane, and whether the state machine has it
    /// resting; `None` when the veto came before the pane was read.
    pub pane: Option<(&'a Pane, bool)>,
}

/// `to=P<n> why=<w> veto=<key|->` and, when read, the pane: waiting
/// for the user and quiet (`awaiting`), resting by the state machine
/// (`resting`), seconds since its transcript was written, the user in
/// it, work in flight, its own timer, helper bound, machine load.  The
/// first part is the change key; `to=-` when no move stands.
fn detail(a: Option<&Answer>) -> (String, String) {
    let Some(a) = a else { return ("to=-".into(), "to=-".into()) };
    let veto = a.veto.map_or("-", Veto::key);
    let mut key = format!("to=P{} why={} veto={veto}", a.to, a.why);
    let Some((p, resting)) = a.pane else { return (key.clone(), key) };
    let b = |x: bool| u8::from(x);
    key.push_str(&format!(" awaiting={} resting={}", b(p.awaiting_user), b(resting)));
    let load = p.host_load.map_or_else(|| "-".to_string(), |l| format!("{l:.2}"));
    let more = format!(
        " idle_s={} user={} flight={} timer={} helper={} load={load}",
        p.idle_for.as_secs(),
        b(p.user_here),
        b(p.work_in_flight),
        b(p.own_timer),
        b(p.helper_bound)
    );
    (key.clone(), key + &more)
}

impl ClaudecodePlugin {
    /// Write the gate's answer for `sid` on `from` when it changed;
    /// `None`: no move stands for the pane.
    pub(super) fn record_gate(&mut self, host: &dyn PluginHost, sid: u64, from: u8, class: Class, a: Option<Answer>) {
        let (key, detail) = detail(a.as_ref());
        if !self.alloc_moved.changed(sid, a.is_some().then_some(key)) {
            return;
        }
        let ev = Event { at: rooms::unix_now(), sid, kind: KIND.into(), profile: Some(from), class: class_word(class).into(), detail };
        if let Err(e) = self.alloc_moved.log().append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn alloc_gate_line_names_the_move_the_veto_and_the_reading() {
        let p = Pane { awaiting_user: false, user_here: false, work_in_flight: true, own_timer: false, idle_for: Duration::from_secs(42), since_last: None, move_in_flight: false, host_load: Some(3.5), helper_bound: false };
        let a = Answer { to: 4, why: "waste", veto: Some(Veto::Working), pane: Some((&p, true)) };
        let (key, line) = detail(Some(&a));
        assert_eq!(key, "to=P4 why=waste veto=working awaiting=0 resting=1");
        assert_eq!(line, "to=P4 why=waste veto=working awaiting=0 resting=1 idle_s=42 user=0 flight=1 timer=0 helper=0 load=3.50");
        let go = Answer { to: 4, why: "waste", veto: None, pane: None };
        assert_eq!(detail(Some(&go)).1, "to=P4 why=waste veto=-");
        assert_eq!(detail(None).1, "to=-");
    }

    #[test]
    fn alloc_gate_writes_a_pane_only_when_its_answer_changes() {
        let mut f = Facts::default();
        let k = |s: &str| Some(s.to_string());
        assert!(!f.changed(1, None), "no move stood, none stands");
        assert!(f.changed(1, k("to=P2 veto=working")));
        assert!(!f.changed(1, k("to=P2 veto=working")));
        assert!(f.changed(1, k("to=P2 veto=settle")));
        assert!(f.changed(1, None));
        assert!(!f.changed(1, None));
        f.changed(2, k("to=P3 veto=-"));
        f.retain(|s| s != 2);
        assert!(f.changed(2, k("to=P3 veto=-")), "a pane gone is new again");
    }

    /// The shell's readers of the log (its rebuild at start, the hours,
    /// the forecast, the move counts) read no `gate` line, so writing
    /// them changes no decision.
    #[test]
    fn alloc_gate_lines_are_read_back_by_nothing_in_the_shell() {
        let dir = std::env::temp_dir().join(format!("marspot-alloc-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut log = EventLog::new(dir.clone());
        let now = 1_795_530_644;
        let ev = |kind: &str| Event { at: now, sid: 7, kind: kind.into(), profile: Some(3), class: "plain".into(), detail: "to=P2 why=waste veto=working".into() };
        assert!(log.append(&ev(KIND)).unwrap());
        log.append(&ev("rest")).unwrap();
        let back: Vec<String> = log.read_since(now - 10, now).into_iter().map(|e| e.kind).collect();
        assert_eq!(back, ["rest"]);
        let text = std::fs::read_to_string(dir.join(format!("{}.tsv", super::super::allocation_events::ymd(now)))).unwrap();
        assert!(text.contains("\tgate\t3\tplain\tto=P2 why=waste veto=working\n"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
