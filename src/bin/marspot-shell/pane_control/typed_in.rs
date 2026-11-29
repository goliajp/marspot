//! When each pane last had input: a key while it had the keyboard, a
//! send through the control socket, or a file drop or mouse report the
//! core told of.  A person's input (keys and what the core told of) is
//! kept apart as well: a send through the socket is a program's, and a
//! program writing into a pane is no person typing there.
//!
//! The key path pays only its one clock store (`Hub::key_pressed`).
//! Which pane a key went to is settled when the keyboard moves (the
//! core's `KeyboardPane`): a key pressed since the keyboard came to a
//! pane went to that pane.

use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

/// Panes remembered; the one with the oldest input goes.
const CAP: usize = 256;

#[derive(Default)]
pub(super) struct TypedIn(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    focus: u64,
    focus_since: Option<SystemTime>,
    /// Per pane: its last input of any kind, and its last by a person.
    last: Vec<(u64, SystemTime, Option<SystemTime>)>,
}

impl Inner {
    fn note(&mut self, sid: u64, at: SystemTime, person: bool) {
        let by = person.then_some(at);
        match self.last.iter_mut().find(|(s, _, _)| *s == sid) {
            Some(e) => {
                e.1 = e.1.max(at);
                e.2 = e.2.max(by);
            }
            None => {
                if self.last.len() >= CAP
                    && let Some(i) = self.last.iter().enumerate().min_by_key(|(_, e)| e.1).map(|(i, _)| i)
                {
                    self.last.swap_remove(i);
                }
                self.last.push((sid, at, by));
            }
        }
    }

    /// The last key, when it went to the pane that has the focus.
    fn key_in_focus(&self, key: Option<SystemTime>) -> Option<SystemTime> {
        key.filter(|k| self.focus != 0 && self.focus_since.is_some_and(|f| *k >= f))
    }
}

impl TypedIn {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The focus moves to `sid` at `now`; `key` is when the last key
    /// was pressed.
    pub(super) fn focused(&self, sid: u64, key: Option<SystemTime>, now: SystemTime) {
        let mut g = self.inner();
        if let Some(k) = g.key_in_focus(key) {
            let was = g.focus;
            g.note(was, k, true);
        }
        g.focus = sid;
        g.focus_since = Some(now);
    }

    /// Something was written into pane `sid` at `at`, by a person or not.
    pub(super) fn sent(&self, sid: u64, at: SystemTime, person: bool) {
        self.inner().note(sid, at, person);
    }

    /// When pane `sid` last had input, as far as this process saw; with
    /// `person`, only a person's.
    pub(super) fn last_input(&self, sid: u64, key: Option<SystemTime>, person: bool) -> Option<SystemTime> {
        let g = self.inner();
        let kept = g.last.iter().find(|(s, _, _)| *s == sid).and_then(|e| if person { e.2 } else { Some(e.1) });
        let now = if g.focus == sid { g.key_in_focus(key) } else { None };
        kept.max(now)
    }
}

impl super::Hub {
    /// When pane `sid` last had input that this process saw.
    pub(crate) fn last_input(&self, sid: u64) -> Option<SystemTime> {
        self.typed.last_input(sid, self.key_at(), false)
    }

    /// Something was written into pane `sid` through this socket; what
    /// the core tells of a person is `user_input`.
    pub(super) fn input_sent(&self, sid: u64) {
        self.typed.sent(sid, SystemTime::now(), false);
    }

    /// When a person last put something into pane `sid`: a key while it
    /// had the keyboard, or what the core told of.
    pub(crate) fn last_typed(&self, sid: u64) -> Option<SystemTime> {
        self.typed.last_input(sid, self.key_at(), true)
    }

    /// The core says the user put something into `sid` other than by a key.
    pub(super) fn user_input(&self, sid: u64) {
        self.typed.sent(sid, SystemTime::now(), true);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(s: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(s)
    }

    #[test]
    fn a_key_belongs_to_the_pane_that_had_the_focus() {
        let t = TypedIn::default();
        t.focused(4, None, at(10));
        assert_eq!(t.last_input(4, Some(at(5)), false), None, "a key before the focus came");
        assert_eq!(t.last_input(4, Some(at(12)), false), Some(at(12)));
        assert_eq!(t.last_input(5, Some(at(12)), false), None);
        // the focus moves on: the key stays with pane 4
        t.focused(5, Some(at(12)), at(20));
        assert_eq!(t.last_input(4, Some(at(12)), false), Some(at(12)));
        assert_eq!(t.last_input(4, Some(at(12)), true), Some(at(12)), "a key is a person's");
        assert_eq!(t.last_input(5, Some(at(12)), false), None);
        t.sent(6, at(30), false);
        assert_eq!(t.last_input(6, None, false), Some(at(30)));
    }

    #[test]
    fn a_send_through_the_socket_is_input_but_no_one_typing() {
        let t = TypedIn::default();
        t.sent(6, at(30), false);
        assert_eq!((t.last_input(6, None, false), t.last_input(6, None, true)), (Some(at(30)), None));
        t.sent(6, at(40), true);
        t.sent(6, at(50), false);
        assert_eq!((t.last_input(6, None, false), t.last_input(6, None, true)), (Some(at(50)), Some(at(40))));
    }

    #[test]
    fn the_record_is_capped() {
        let t = TypedIn::default();
        for sid in 0..(CAP as u64 + 10) {
            t.sent(sid + 1, at(sid), false);
        }
        assert_eq!(t.inner().last.len(), CAP);
        assert_eq!(t.last_input(1, None, false), None, "the oldest went");
        assert!(t.last_input(CAP as u64 + 10, None, false).is_some());
    }
}
