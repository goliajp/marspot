//! A `gate` fact in `alloc_events` each time the main thread's answer
//! about a pane's resting move changes: the move it stands for, the
//! veto that holds it (`-`: none, it goes) and what the gate read of the
//! pane to say so.  The state machine's reading of a pane is the main
//! thread's own and is in no other line, so without this a reader of
//! the log cannot tell why a decided move waited.
//!
//! Written on a change of the move, the veto or the pane's resting
//! state only, never once per pass, and once (`to=-`) when no move
//! stands for the pane any more: the gate said so, or a pass of the
//! sweep went by without asking it about the pane.  Nothing in the
//! shell reads it back, so it is one of the kinds a day's budget drops
//! past its soft size.

use marspot_term::id_hash::IdMap;

use super::allocation_adapter::{class_word, events_dir};
use super::allocation_events::{Event, EventLog};
use super::rebalance::{Pane, Veto};
use super::*;
use crate::plugins::allocation::Class;

/// The kind of the line.
pub(super) const KIND: &str = "gate";

/// The gate's last answer for a pane, what its `to=-` line is written
/// with, and whether this pass asked the gate about it.
#[derive(Debug)]
struct Said {
    key: String,
    from: u8,
    class: Class,
    asked: bool,
}

/// The event log the main thread appends to, and the gate's last answer
/// for each pane.
#[derive(Debug, Default)]
pub(super) struct Facts {
    log: Option<EventLog>,
    said: IdMap<u64, Said>,
}

impl Facts {
    pub(super) fn log(&mut self) -> &mut EventLog {
        self.log.get_or_insert_with(|| EventLog::new(events_dir(&marspot::paths::state_root())))
    }

    /// Whether the answer `key` for `sid` (`None`: no move stands) is
    /// the last one; a pane with the same answer counts as asked this
    /// pass.
    fn same(&mut self, sid: u64, key: Option<&str>) -> bool {
        match (key, self.said.get_mut(&sid)) {
            (Some(k), Some(s)) if s.key == k => {
                s.asked = true;
                true
            }
            (Some(_), _) => false,
            (None, s) => s.is_none(),
        }
    }

    /// Keep `key` as the answer for `sid` (`None`: no move stands).
    fn keep(&mut self, sid: u64, from: u8, class: Class, key: Option<String>) {
        match key {
            Some(key) => drop(self.said.insert(sid, Said { key, from, class, asked: true })),
            None => drop(self.said.remove(&sid)),
        }
    }

    /// The panes with an answer standing that this pass did not ask the
    /// gate about, forgotten, with what their `to=-` line needs; the rest
    /// start the next pass unasked.
    fn unasked(&mut self) -> Vec<(u64, u8, Class)> {
        let mut out = Vec::new();
        self.said.retain(|sid, s| {
            if !s.asked {
                out.push((*sid, s.from, s.class));
            }
            std::mem::replace(&mut s.asked, false)
        });
        out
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
/// (`resting`); the change key.
fn key(a: &Answer) -> String {
    let veto = a.veto.map_or("-", Veto::key);
    let mut key = format!("to=P{} why={} veto={veto}", a.to, a.why);
    if let Some((p, resting)) = a.pane {
        key.push_str(&format!(" awaiting={} resting={}", u8::from(p.awaiting_user), u8::from(resting)));
    }
    key
}

/// The line: the key and, when the pane was read, seconds since its
/// transcript was written, the user in it, work in flight, its own
/// timer, helper bound, machine load.
fn detail(key: &str, a: &Answer) -> String {
    let Some((p, _)) = a.pane else { return key.to_string() };
    let b = |x: bool| u8::from(x);
    let load = p.host_load.map_or_else(|| "-".to_string(), |l| format!("{l:.2}"));
    format!(
        "{key} idle_s={} user={} flight={} timer={} helper={} load={load}",
        p.idle_for.as_secs(),
        b(p.user_here),
        b(p.work_in_flight),
        b(p.own_timer),
        b(p.helper_bound)
    )
}

impl ClaudecodePlugin {
    /// Write the gate's answer for `sid` on `from` when it changed;
    /// `None`: no move stands for the pane.
    pub(super) fn record_gate(&mut self, host: &dyn PluginHost, sid: u64, from: u8, class: Class, a: Option<Answer>) {
        let key = a.as_ref().map(key);
        if self.alloc_moved.same(sid, key.as_deref()) {
            return;
        }
        let detail = match (&a, &key) {
            (Some(a), Some(k)) => detail(k, a),
            _ => "to=-".to_string(),
        };
        self.alloc_moved.keep(sid, from, class, key);
        self.append_gate(host, sid, from, class, detail);
    }

    /// At the end of a sweep: `to=-` for each pane whose answer stood
    /// but that no path of this pass asked the gate about.
    pub(super) fn close_unasked_gates(&mut self, host: &dyn PluginHost) {
        for (sid, from, class) in self.alloc_moved.unasked() {
            self.append_gate(host, sid, from, class, "to=-".to_string());
        }
    }

    fn append_gate(&mut self, host: &dyn PluginHost, sid: u64, from: u8, class: Class, detail: String) {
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
        let k = key(&a);
        assert_eq!(k, "to=P4 why=waste veto=working awaiting=0 resting=1");
        assert_eq!(detail(&k, &a), "to=P4 why=waste veto=working awaiting=0 resting=1 idle_s=42 user=0 flight=1 timer=0 helper=0 load=3.50");
        let go = Answer { to: 4, why: "waste", veto: None, pane: None };
        assert_eq!(detail(&key(&go), &go), "to=P4 why=waste veto=-");
    }

    /// What `record_gate` decides, without the log: whether a line is
    /// written for the answer.
    fn answer(f: &mut Facts, sid: u64, k: Option<&str>) -> bool {
        let new = !f.same(sid, k);
        if new {
            f.keep(sid, 3, Class::Plain, k.map(str::to_string));
        }
        new
    }

    #[test]
    fn alloc_gate_writes_a_pane_only_when_its_answer_changes() {
        let mut f = Facts::default();
        assert!(!answer(&mut f, 1, None), "no move stood, none stands");
        assert!(answer(&mut f, 1, Some("to=P2 veto=working")));
        assert!(!answer(&mut f, 1, Some("to=P2 veto=working")));
        assert!(answer(&mut f, 1, Some("to=P2 veto=settle")));
        assert!(answer(&mut f, 1, None));
        assert!(!answer(&mut f, 1, None));
        answer(&mut f, 2, Some("to=P3 veto=-"));
        f.retain(|s| s != 2);
        assert!(answer(&mut f, 2, Some("to=P3 veto=-")), "a pane gone is new again");
    }

    /// A pane the sweep stops asking the gate about (its move went to
    /// the plan's executor, its account ran out, no account lasts with
    /// it) gets its `to=-` at the end of that pass, once, so a reader
    /// never takes the old answer as standing; a pane asked again with
    /// the same answer writes nothing.
    #[test]
    fn alloc_gate_a_pane_not_asked_in_a_pass_has_no_move_standing() {
        let mut f = Facts::default();
        answer(&mut f, 1, Some("to=P2 veto=working"));
        answer(&mut f, 2, Some("to=P4 veto=-"));
        assert!(f.unasked().is_empty(), "both asked in the first pass");
        // the second pass asks about pane 1 only
        assert!(!answer(&mut f, 1, Some("to=P2 veto=working")));
        assert_eq!(f.unasked(), [(2, 3, Class::Plain)]);
        // pane 2's answer is gone: the next pass writes nothing more for it
        assert!(!answer(&mut f, 1, Some("to=P2 veto=working")));
        assert!(f.unasked().is_empty());
        assert!(answer(&mut f, 2, Some("to=P4 veto=-")), "asked again, its answer is new");
        assert!(!answer(&mut f, 1, Some("to=P2 veto=working")));
        assert!(f.unasked().is_empty(), "both asked in that pass");
        // a pass that asks about no pane closes every answer
        let mut gone = f.unasked();
        marspot_sort::by_key(&mut gone, |g| g.0);
        assert_eq!(gone, [(1, 3, Class::Plain), (2, 3, Class::Plain)]);
        assert!(f.unasked().is_empty());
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
