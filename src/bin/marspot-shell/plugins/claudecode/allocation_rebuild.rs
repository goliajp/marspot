//! The allocation read back from the kept days of events at start.

use super::*;

impl Allocation {
    /// What every kept day of events says each pane was last, and what
    /// the last fifteen hours say it used, as if the shell had been
    /// running all along.
    pub(in super::super) fn rebuild(&mut self, now: i64) {
        self.rebuilt = true;
        let events = self.events.read_since(now - KEEP_DAYS * DAY, now);
        for e in &events {
            // a new helper's lines, written before it has a pane, and
            // the hours of panes that may run no claude
            if e.sid == 0 || e.kind == "attend" {
                continue;
            }
            if e.kind == "bound" && e.profile.is_none() {
                self.last.remove(&e.sid);
                self.used.remove(&e.sid);
                continue;
            }
            let l = self.last.entry(e.sid).or_default();
            match e.kind.as_str() {
                "bound" => {
                    if let Some(was) = l.profile {
                        l.left = Some((was, e.at));
                    }
                    l.profile = e.profile;
                    l.bound_at = Some(e.at);
                    l.would = None;
                    l.would_seen = Default::default();
                    l.session = session_of(&e.detail);
                }
                "session" => l.session = session_of(&e.detail),
                "switch_cost" => {
                    if let Some(got) = Sample::parse(e.at, &e.detail) {
                        self.switch.fit.add(&got);
                    }
                }
                "rest" | "busy" => {
                    let rest = e.kind == "rest";
                    if l.resting != Some(rest) {
                        l.busy_since = (!rest).then_some(e.at);
                    }
                    l.resting = Some(rest);
                }
                "refused" => l.refused_at = at_of(&e.detail),
                "marked" => l.marked_at = at_of(&e.detail),
                "would_move" => {
                    if let Some(to) = e.detail.split(' ').find_map(|w| w.strip_prefix("to=P")).and_then(|p| p.parse().ok()) {
                        l.would_news(to);
                    }
                }
                "used" if e.at > now - WINDOW_S => {
                    let model = e.detail.split(' ').find_map(|w| w.strip_prefix("model="));
                    if let (Some(m), Some(t)) = (model, Tokens::parse(&e.detail)) {
                        self.used.entry(e.sid).or_default().add(e.at, class_of(m), weeks(m, &t));
                    }
                }
                _ => {}
            }
        }
        self.count_from(&events, now);
        for (sid, l) in &self.last {
            if let Some(at) = l.bound_at {
                self.used.entry(*sid).or_default().watched(at);
            }
        }
        for u in self.used.values_mut() {
            u.prune(now);
        }
    }
}

/// The session a `bound` or `session` line names.
fn session_of(detail: &str) -> Option<String> {
    detail.split(' ').find_map(|w| w.strip_prefix("session=")).map(str::to_string)
}
