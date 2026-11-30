//! What is seen of one kept pane: open, live, what is in front of its
//! shell, whether it was typed into.

use std::time::SystemTime;

use marspot_term::kept_panes::Kept;

use super::decide::Seen;
use super::line::{agent_of, looks_like};
use super::KeptPlugin;
use crate::observe::Observation;
use crate::plugins::cold_restore as cold;

impl KeptPlugin {
    pub(super) fn seen(&mut self, obs: &Observation, k: &Kept) -> Seen {
        let Some(sid) = k.sid.filter(|s| self.open.contains(s)) else { return Seen::default() };
        let Some(s) = obs.session(sid).filter(|s| s.live) else { return Seen { open: true, ..Seen::default() } };
        let Some(shell) = s.shell else { return Seen { open: true, ..Seen::default() } };
        let from = cold::started(shell);
        let by_hub = cold::hub_last_input(sid).is_some_and(|t| t >= from);
        if by_hub {
            let rows = &self.rows;
            if let Some(text) = self.touched.note(sid, shell, |s| rows.iter().any(|r| r.sid == Some(s)))
                && let (Some(io), Some(path)) = (&self.io, self.touched.path())
            {
                io.write_touched(path.clone(), text);
            }
        }
        let agent = agent_of(&k.agent).is_some_and(|a| s.agent(|p| looks_like(a)(&p.row)).is_some());
        Seen {
            open: true,
            live: true,
            front: s.front().is_some(),
            agent,
            typed: by_hub || self.touched.has(sid, shell),
            shell_age: SystemTime::now().duration_since(from).unwrap_or_default(),
            opened_here: self.opened_here.contains(&sid),
        }
    }
}
