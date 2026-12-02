//! Every agent session in a marspot pane is addressed by that pane's
//! name -- the one drawn on the pane (`spg`, or `spg#3381` when two
//! panes share the directory name) -- whether it is a Codex, Gemini,
//! Kimi or Claude session.  The names live in a table marspot writes
//! (`marspot_peer::panes`) with each pane's code and agent, read by
//! the MCP tools and the Claude Code hooks; no session's own record is
//! renamed.  The Codex, Gemini and Kimi records are marspot's own, so
//! they carry the pane's name too.
//!
//! A Claude session is a pane's only when it is the pane's agent, the
//! program in front of the pane; one started by another program in the
//! pane is that program's tool and gets no name.  A pane still counted
//! twice would give both the same name, so such a pane is left out of
//! the table.

use std::collections::{HashMap, HashSet};

use marspot_peer::panes::{self, Pane, Table};
use marspot_peer::registry;
use marspot_term::{lx_info, lx_warn};

use super::worker::{now_ms, write_record, Worker};

/// What naming needs from one look at the panes.
pub(super) struct Panes {
    /// Pane id → its name as drawn.
    pub names: HashMap<u64, String>,
    /// Pane id → its base name (given, else its directory's), its code, and whether it is a
    /// shadow pane.
    ids: HashMap<u64, (String, Option<u16>, bool)>,
    /// The claude in front of a pane → that pane.
    claude: HashMap<i32, u64>,
}

impl Panes {
    pub fn look() -> Panes {
        Panes::of(&crate::observe::shared().latest())
    }

    fn of(obs: &crate::observe::Observation) -> Panes {
        let refs = crate::ShellApp::pane_refs_in(obs);
        let names = marspot::pane_name::assign(&refs).into_iter().collect();
        let ids = refs.into_iter().map(|p| (p.sid, (p.base(), p.code, p.shadow))).collect();
        let claude = obs
            .live()
            .filter_map(|s| crate::plugins::claudecode::pane_claude(s).map(|p| (p.row.pid, s.entry.id)))
            .collect();
        Panes { names, ids, claude }
    }

    /// The table entry for the session `pid` in pane `sid`.
    fn entry(&self, sid: u64, pid: i32, socket: &str, agent: &str) -> Option<Pane> {
        let (base, code, shadow) = self.ids.get(&sid)?;
        Some(Pane {
            name: self.names.get(&sid)?.clone(),
            pid,
            socket: socket.to_string(),
            code: *code,
            base: Some(base.clone()),
            agent: Some(agent.to_string()),
            shadow: *shadow,
            routed: false,
            sid: Some(sid),
            address: None,
        })
    }

    /// The code of every pane, agent or not.
    pub(super) fn codes(&self) -> Vec<u16> {
        let mut out: Vec<u16> = self.ids.values().filter_map(|(_, code, _)| *code).collect();
        out.sort_unstable();
        out
    }

    /// The pane whose agent is the claude `pid`.
    pub(super) fn pane_of(&self, pid: i32) -> Option<u64> {
        self.claude.get(&pid).copied()
    }
}

/// Which Claude sessions go in the table: `(pane, pid)` pairs, and the
/// panes holding more than one agent.  Pure, for the tests.
pub(super) fn plan(claude_pids: &[i32], codex_panes: &[u64], pane_of: impl Fn(i32) -> Option<u64>) -> (Vec<(u64, i32)>, HashSet<u64>) {
    let claude: Vec<(u64, i32)> = claude_pids.iter().filter_map(|&pid| pane_of(pid).map(|sid| (sid, pid))).collect();
    let mut count: HashMap<u64, usize> = HashMap::new();
    for (sid, _) in &claude {
        *count.entry(*sid).or_default() += 1;
    }
    for sid in codex_panes {
        *count.entry(*sid).or_default() += 1;
    }
    let crowded: HashSet<u64> = count.into_iter().filter(|(_, n)| *n > 1).map(|(sid, _)| sid).collect();
    (claude.into_iter().filter(|(sid, _)| !crowded.contains(sid)).collect(), crowded)
}

/// The agent panes that have no inbox, as `(pane, the agent's pid,
/// agent)`, from every pane an agent was seen in.  A pane that has a
/// binding is not one of them, whatever a view a tick older says.
pub(super) fn without_inbox(
    seen: impl Iterator<Item = (u64, i32, &'static str)>,
    bound: &HashSet<u64>,
) -> Vec<(u64, i32, &'static str)> {
    let mut out: Vec<(u64, i32, &'static str)> = seen.filter(|(sid, _, _)| !bound.contains(sid)).collect();
    marspot_sort::all(&mut out);
    out.dedup();
    out
}

impl Worker {
    /// Bring every name in line with its pane: the table, and the Codex
    /// records.
    pub(super) fn rename_pass(&mut self) {
        let look = Panes::look();
        let dirs = registry::default_dirs();
        let mut claude: Vec<(i32, Option<String>)> = Vec::new();
        for d in &dirs {
            for e in registry::list_live(d) {
                if !e.ours && !claude.iter().any(|(p, _)| *p == e.pid) {
                    claude.push((e.pid, e.socket));
                }
            }
        }
        let pids: Vec<i32> = claude.iter().map(|(p, _)| *p).collect();
        let bound: HashSet<u64> = self.bindings.keys().chain(self.gemini.keys()).copied().collect();
        let codex = self.wants.iter().map(|w| (w.sid, w.codex.pid, "codex"));
        let gemini = self.gemini_waiting.iter().map(|(sid, g)| (*sid, g.pid, "gemini"));
        let kimi = self.kimi_waiting.iter().map(|(sid, k)| (*sid, k.pid, "kimi"));
        let waiting = without_inbox(codex.chain(gemini).chain(kimi), &bound);
        let ours: Vec<u64> = bound.iter().copied().chain(waiting.iter().map(|(sid, _, _)| *sid)).collect();
        let (named, crowded) = plan(&pids, &ours, |pid| look.pane_of(pid));
        for sid in &crowded {
            if self.crowded.insert(*sid) {
                lx_info!("peerbus.names.crowded", "a pane runs two agents; it is left out of the names", sid = *sid);
            }
        }
        self.crowded.retain(|sid| crowded.contains(sid));
        let now = now_ms();

        let mut table: Vec<Pane> = Vec::new();
        for (sid, pid) in named {
            let Some((_, Some(socket))) = claude.iter().find(|(p, _)| *p == pid) else { continue };
            table.extend(look.entry(sid, pid, socket, "claude"));
        }
        let codex = self.bindings.iter_mut().map(|(sid, b)| (sid, &mut b.record));
        let gemini = self.gemini.iter_mut().map(|(sid, g)| (sid, &mut g.record));
        for (sid, record) in codex.chain(gemini) {
            if crowded.contains(sid) {
                continue;
            }
            let Some(want) = look.names.get(sid) else { continue };
            table.extend(look.entry(*sid, record.pid, &record.socket, record.agent.as_str()));
            if record.name == *want {
                continue;
            }
            lx_info!("peerbus.names.codex", "session renamed after its pane", sid = *sid, old = record.name.clone(), new = want.clone());
            record.name = want.clone();
            record.name_since_ms = now;
            write_record(&dirs, record);
        }
        // an agent whose session is not known is there all the same:
        // listed without an inbox, so the name it shares with a pane
        // that has one is not taken for that pane
        for (sid, pid, agent) in waiting {
            if !crowded.contains(&sid) {
                table.extend(look.entry(sid, pid, "", agent));
            }
        }
        marspot_sort::by(&mut table, |a, b| (&a.name, a.pid).cmp(&(&b.name, b.pid)));
        // each pane's own address, which the message process serves
        let dir = self.sock_dir().ok();
        for p in &mut table {
            p.address = dir.as_deref().zip(p.code).map(|(d, c)| panes::address_for(d, &self.owner, c).to_string_lossy().into_owned());
        }
        if table != self.pane_table {
            self.write_pane_table(&table);
        }
        self.tell_mail(look.codes(), &self.pane_table.clone());
    }

    fn write_pane_table(&mut self, table: &[Pane]) {
        let me = std::process::id() as i32;
        let Some(proc_start) = marspot_peer::proc::lstart(me) else { return };
        let t = Table { owner: self.owner.clone(), pid: me, proc_start, panes: table.to_vec() };
        match panes::write(&t) {
            Ok(()) => {
                lx_info!("peerbus.names.table", "pane names written", panes = table.len());
                self.pane_table = table.to_vec();
                // a row's agent is read from this table
                crate::pane_control::panes_changed();
            }
            Err(e) => lx_warn!("peerbus.names.write_failed", &e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_with_two_agents_renames_neither() {
        let pane_of = |pid: i32| match pid {
            10 | 11 => Some(1), // two claude sessions in pane 1
            20 => Some(2),      // claude in pane 2, which also runs codex
            30 => Some(3),
            _ => None, // not in any marspot pane
        };
        let (rename, crowded) = plan(&[10, 11, 20, 30, 99], &[2, 4], pane_of);
        assert_eq!(rename, vec![(3, 30)]);
        assert_eq!(crowded, HashSet::from([1, 2]));
    }

    /// A claude that the claude in front of the pane started is not
    /// the pane's, and does not crowd it.
    #[test]
    fn only_the_claude_in_front_is_named_for_the_pane() {
        use crate::plugins::pty_op::front::tests::{shell_on_a_pty, wait_for};
        let (mut sh, mut m) = shell_on_a_pty();
        let shell = sh.id() as i32;
        let line = b"(exec -a claude /bin/bash -c '(exec -a claude /bin/sleep 30) & wait')\n";
        std::io::Write::write_all(&mut m, line).unwrap();
        let look = || {
            crate::observe::Observation::from_parts(
                std::time::Instant::now(),
                marspot_proc::ProcTable::take(),
                vec![(crate::observe::tests::entry(1, 1, shell), true)],
                |r| marspot_proc::proc_argv(r.pid).map(std::sync::Arc::<[String]>::from),
            )
        };
        let claudes = |obs: &crate::observe::Observation| -> Vec<i32> {
            let s = obs.session(1).expect("the pane is in the observation");
            s.descendants.iter().filter(|p| p.name() == "claude").map(|p| p.row.pid).collect()
        };
        let ready = wait_for(|| claudes(&look()).len() == 2 && Panes::of(&look()).claude.len() == 1);
        let obs = look();
        let both = claudes(&obs);
        let panes = Panes::of(&obs);
        let started: Vec<i32> = obs.session(1).unwrap().descendants.iter().map(|p| p.row.pid).collect();
        let _ = sh.kill();
        let _ = sh.wait();
        for pid in started {
            let _ = marspot_proc::kill_pid(pid, libc::SIGKILL);
        }
        assert!(ready, "the claude in front never showed up with a claude under it");
        let named: Vec<Option<u64>> = both.iter().map(|&pid| panes.pane_of(pid)).collect();
        assert_eq!(named.iter().filter(|n| **n == Some(1)).count(), 1, "{named:?}");
        let (rename, crowded) = plan(&both, &[], |pid| panes.pane_of(pid));
        assert_eq!(rename.len(), 1);
        assert!(crowded.is_empty());
    }

    /// Every pane an agent runs in is in the table: with an inbox when
    /// its session is known, without one otherwise.
    #[test]
    fn an_agent_pane_without_a_binding_is_listed_without_an_inbox() {
        let seen = [(1, 100, "codex"), (2, 200, "codex"), (3, 300, "gemini"), (4, 400, "kimi")];
        let bound = HashSet::from([1, 3]);
        assert_eq!(without_inbox(seen.into_iter(), &bound), vec![(2, 200, "codex"), (4, 400, "kimi")]);
        // a pane with two agents and no binding counts twice, and so is crowded
        let both = without_inbox([(5, 500, "codex"), (5, 501, "kimi")].into_iter(), &HashSet::new());
        let (_, crowded) = plan(&[], &both.iter().map(|(sid, _, _)| *sid).collect::<Vec<_>>(), |_| None);
        assert_eq!(crowded, HashSet::from([5]));
    }
}
