//! gemini — Google's gemini-cli, given the pane affordances codex has:
//! a badge that says which account and model a pane is on, a menu to
//! move it to another account, and a handoff to and from the other
//! agents.
//!
//! The same rule the codex plugin states applies here: nothing is done
//! on a guess about the user's agent.  A pane whose gemini cannot be
//! tied to exactly one session file keeps its badge — the account comes
//! from the process itself — but offers nothing that needs the session.
//!
//! What is deliberately absent:
//!
//! - Activity reports.  The shell keeps one activity per pane and the
//!   claudecode plugin already answers `Absent` for every pane without
//!   claude, so a second reporter would only take turns with it.  The
//!   session file could not carry the report anyway: a reply is
//!   recorded before its tool calls are, so "the model has finished"
//!   and "a tool is waiting for approval" are the same last record.
//!
//! A pane whose account refused its model for the day is moved by the
//! shared allocation (`alloc`) only when `gemini.allocation` says so;
//! off, the default, leaves every pane where it is.

mod account;
mod alloc;
mod alloc_helper;
mod alloc_wire;
mod badge;
mod hand_off;
mod model;
mod others;
mod pane;
mod peer;
mod quota;
pub(in crate::plugins) mod screen;
mod session;
mod session_files;
mod switch_rules;
mod see;
mod cold;

use std::path::PathBuf;
use std::time::SystemTime;

use super::{LogLevel, Plugin, PluginError, PluginHost, PluginMetadata, PLUGIN_API_VERSION};
use crate::observe::Proc;
use crate::plugins::{handoff, pidtree};
use marspot::ui::strings::{self, Arg};

use badge::{badge_text, publish_badge};
use pane::{profile_of, profile_switch_op, ArgvFacts, PaneGemini};
use session::{Asker, SessionIndex};

pub(in crate::plugins) use alloc_helper::helper_pick;
pub(crate) use model::is_model;
pub(crate) use others::look as look_at_processes;
pub(crate) use pane::{config_dir, handoff_homes, launch, profile_dirs, profile_dirs_in};
pub(crate) use peer::{peers, Peer, Peers};
pub(crate) use session::{by_id as session_by_id, head_id as session_id_of};
#[cfg(test)]
pub(crate) use session::fixture;

/// Is this argv the gemini CLI?
///
/// Two shapes.  The standalone build is an executable called `gemini`.
/// An npm install is `node` running a script called `gemini` (the bin
/// link) or `gemini.js` (what the link resolves to once gemini
/// relaunches itself); the script is the first argument that is not a
/// node flag.  Both names must match exactly, so a helper such as
/// `gemini-helper` is not taken for the agent.
fn argv_is_gemini(argv: &[String]) -> bool {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let Some(argv0) = argv.first().map(|a| base(a)) else { return false };
    match argv0.as_str() {
        "gemini" => true,
        "node" => argv[1..]
            .iter()
            .find(|a| !a.starts_with('-'))
            .is_some_and(|script| matches!(base(script).as_str(), "gemini" | "gemini.js")),
        _ => false,
    }
}

/// Is this descendant the gemini CLI?
pub fn looks_like_gemini(d: &pidtree::ProcRow) -> bool {
    pidtree::proc_argv(d.pid).is_some_and(|argv| argv_is_gemini(&argv))
}

pub(crate) fn is_gemini(p: &Proc) -> bool {
    p.argv.as_deref().is_some_and(argv_is_gemini)
}

/// The gemini a pane is running, and the process of it doing the work.
///
/// Bound by the rule in [`Session::agent`](crate::observe::Session::agent):
/// the gemini in front of the pane.  One that runs under another
/// program, an agent or not, is that program's tool and is left alone.
/// gemini relaunches itself as a child of the same name, so the one in
/// front normally has a second under it; they are one agent, bound once.
pub(super) fn agent_in(s: &crate::observe::Session) -> Option<(&Proc, pidtree::ProcId)> {
    let outer = s.agent(is_gemini)?;
    let descendants = &s.descendants;
    let mut worker = outer;
    while let Some(child) = descendants.iter().find(|p| p.row.ppid == worker.row.pid && is_gemini(p)) {
        worker = child;
    }
    Some((outer, worker.row.id()))
}

/// One pane's gemini as this tick saw it, before its session is asked
/// for.
struct Seen {
    sid: u64,
    shell_pid: i32,
    gemini: pidtree::ProcId,
    worker: pidtree::ProcId,
    started: SystemTime,
    root: PathBuf,
    cwd: Option<String>,
    args: ArgvFacts,
}

pub struct GeminiPlugin {
    initialised: bool,
    /// Last badge published per session, for the log and for knowing
    /// which badges are this plugin's to clear.
    last_badge: std::collections::HashMap<u64, String>,
    sessions: SessionIndex,
    /// What each gemini pane is running, for the badge menu.
    panes: std::collections::HashMap<u64, PaneGemini>,
    /// What each gemini process's environment says about its home and
    /// its model, read once per process.
    env: crate::observe::EnvCache,
    /// The model each gemini process started with.
    starts: model::Starts,
    /// A tick has run since the last gemini left the panes: what it
    /// publishes is what a tick with no gemini publishes.
    looked: bool,
    alloc: alloc_wire::AllocPass,
    cold: crate::plugins::cold_resume::Cold,
    /// The gemini processes seen in front of panes, for starts by hand.
    launched: crate::plugins::launches::Seen,
    guard: crate::plugins::switch_guard::Guard,
}

const COLD: crate::plugins::cold_resume::Kind = crate::plugins::cold_resume::Kind {
    agent: handoff::Agent::Gemini,
    op_name: "gemini.cold_restore",
    looks_like: looks_like_gemini,
    in_pane: |s| s.descendants.iter().any(is_gemini),
};

impl GeminiPlugin {
    pub fn new() -> Self {
        Self {
            initialised: false,
            last_badge: std::collections::HashMap::new(),
            sessions: SessionIndex::default(),
            panes: std::collections::HashMap::new(),
            env: crate::observe::EnvCache::default(),
            starts: model::Starts::default(),
            looked: false,
            alloc: alloc_wire::AllocPass::default(),
            cold: crate::plugins::cold_resume::Cold::new(COLD),
            launched: Default::default(),
            guard: crate::plugins::switch_guard::Guard::new("gemini"),
        }
    }
}

impl Default for GeminiPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for GeminiPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: "gemini",
            api_version: PLUGIN_API_VERSION,
            // the cadence of the other two agents; the badge moves only
            // when the model or the account does
            tick_interval_ms: 2000,
        }
    }

    fn init(&mut self, host: &dyn PluginHost) -> Result<(), PluginError> {
        self.cold.load(host);
        self.guard.load(host, alloc::events_dir(&marspot::paths::state_root()));
        self.initialised = true;
        Ok(())
    }

    fn on_pane_focused(&mut self, _host: &dyn PluginHost, sid: u64) {
        self.alloc.focused = Some(sid);
    }

    /// Right-click on the badge: the account profiles, then the other
    /// agents this conversation can be handed to.  A pane that is not
    /// gemini's gets no rows from here; every plugin is asked about
    /// every pane.
    fn pane_badge_menu(
        &mut self,
        _host: &dyn PluginHost,
        shelld_session_id: u64,
    ) -> Vec<marspot::shell_proto::PaneBadgeMenuItem> {
        let Some(pane) = self.panes.get(&shelld_session_id) else {
            return Vec::new();
        };
        let mut rows: Vec<_> = profile_dirs()
            .iter()
            .map(|(n, _)| marspot::shell_proto::PaneBadgeMenuItem {
                // the tag carries the profile number, so a profile
                // created between the menu and the click cannot shift
                // the rows
                tag: handoff::profile_tag(handoff::Agent::Gemini, *n),
                label: strings::text(Arg::ProfileRow { n: *n, current: pane.profile == Some(*n) }),
            })
            .collect();
        rows.extend(handoff::menu_rows(handoff::Agent::Gemini));
        rows
    }

    fn on_pane_badge_menu_action(&mut self, host: &dyn PluginHost, shelld_session_id: u64, tag: u32) {
        // every plugin hears every pick; only gemini's own rows are read,
        // and only on a pane that runs gemini
        let Some(pick) = handoff::parse_tag(handoff::Agent::Gemini, tag) else {
            return;
        };
        let Some(pane) = self.panes.get(&shelld_session_id).cloned() else {
            return;
        };
        let profile = match pick {
            handoff::Pick::HandOff(to, n) => {
                self.hand_off(host, shelld_session_id, &pane, to, n);
                return;
            }
            handoff::Pick::Profile(n) => n,
        };
        if pane.profile == Some(profile) {
            return; // already there; a stale menu is not a request
        }
        let warn = |tag: &str, why: &str| {
            host.log(LogLevel::Warn, tag, &format!("pane {shelld_session_id}: {why}; not switching"));
        };
        let Some((_, dir)) = profile_dirs().into_iter().find(|(n, _)| *n == profile) else {
            return warn("profile.gone", &format!("profile {profile} no longer exists"));
        };
        let (Some(session), Some(cwd)) = (pane.session.as_deref(), pane.cwd.as_deref()) else {
            return warn("cycle.no_session", "its session could not be told");
        };
        // Sessions live inside the home.  One that the target home does
        // not hold cannot be resumed there, and finding that out after
        // the running gemini was stopped would leave the pane with
        // neither.
        if session_by_id(&config_dir(&dir), cwd, session).is_none() {
            return warn("cycle.session_not_there", &format!("profile {profile} does not hold session {session}"));
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        let Some(op) = profile_switch_op(&pane, profile, &dir, session, &home).map(|op| op.card(alloc_wire::switch_card(&pane, profile, marspot::shell_proto::BusyWhy::AccountAsked, session))) else {
            return warn("cycle.no_command", "the resume line cannot be built");
        };
        match host.submit_pty_op(shelld_session_id, op) {
            Ok(()) => self.guard.picked(host, shelld_session_id, profile),
            Err(e) => host.log(LogLevel::Warn, "cycle.submit_failed", &format!("pane {shelld_session_id}: {e}")),
        }
    }

    /// With gemini in no pane and the last tick having found none, a
    /// tick repeats what that one published; a gemini starting in a pane
    /// changes what the observer sees, and its knock brings the tick.
    fn tick_due(&self) -> super::TickDue {
        if !self.initialised {
            return super::TickDue::Event;
        }
        let obs = crate::observe::shared().latest();
        let none = self.looked && self.last_badge.is_empty() && self.panes.is_empty() && !obs.sessions.iter().any(|s| agent_in(s).is_some()) && !self.cold.pending(&obs);
        if none { super::TickDue::Event } else { super::TickDue::Cadence }
    }

    fn tick(&mut self, host: &dyn PluginHost) {
        if !self.initialised {
            return;
        }
        // The observer's view, up to its interval old; this runs on the
        // main thread, which must not walk the process table.
        let obs = crate::observe::shared().latest();
        self.rules_inbox(host);
        crate::plugins::handoff::launch_flags::note(&obs, crate::plugins::handoff::Agent::Gemini, |s| agent_in(s).map(|(p, _)| p));
        self.env.prune(&obs);
        let Some(user_home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        let seen: Vec<Seen> = obs.sessions.iter().filter_map(|s| self.see(s, &user_home)).collect();
        self.looked = seen.is_empty();
        let live: Vec<pidtree::ProcId> = seen.iter().map(|s| s.gemini).collect();
        others::panes_started(live.iter().map(|g| g.start_us / 1000).min());
        self.sessions.retain(&live);
        self.starts.retain(&live);
        self.panes.retain(|sid, _| seen.iter().any(|s| s.sid == *sid));
        let mut peers = Peers { bound: Vec::new(), all_known: true, unbound: Vec::new() };
        let mode = marspot::settings::get().gemini_allocation;
        self.sessions.set_quota(mode != marspot::settings::AgentAllocation::Off);
        let mut gather = alloc_wire::Gather::new(mode, &obs);

        for s in &seen {
            let cfg = config_dir(&s.root);
            // The newest file in a directory belongs to one process: it
            // is this one's only while no other gemini, in a pane or
            // not, has been there under the same home since it started.
            let lone = s
                .cwd
                .as_deref()
                .is_some_and(|cwd| others::alone(s.gemini, &others::place(&s.root, cwd), s.gemini.start_us / 1000));
            let facts = s.cwd.as_deref().and_then(|cwd| {
                self.sessions.facts(&Asker {
                    proc: s.gemini,
                    started: s.started,
                    config_dir: &cfg,
                    cwd,
                    session: s.args.session.as_deref(),
                    lone,
                })
            });
            match (&facts, &s.cwd) {
                (Some(f), Some(cwd)) => {
                    peers.bound.push(Peer { sid: s.sid, gemini: s.gemini, session: f.session.clone(), cwd: cwd.clone() });
                }
                _ => {
                    peers.all_known = false;
                    peers.unbound.push((s.sid, s.gemini));
                }
            }
            let profile = profile_of(&s.root);
            let refused = facts.as_ref().and_then(|f| f.said.as_ref()).and_then(|x| x.refused.as_ref());
            let refused_at = refused.map(|r| r.at);
            gather.push(s.sid, s.gemini, s.worker, refused, self.sessions.written(s.gemini));
            // What the process started with holds until its session file
            // says otherwise, so it is used alone only while a file is
            // still to come: not for a process whose file cannot be told,
            // and not while a file is only partly read.
            let started = self.starts.of(s.gemini);
            let (shown, carried) = match facts.as_ref().map(|f| f.said.as_ref()) {
                Some(Some(said)) => (model::shown(started, Some(said)), model::carried(started, Some(said))),
                Some(None) => (None, None),
                None if lone || s.args.session.is_some() => (model::shown(started, None), model::carried(started, None)),
                None => (None, None),
            };
            publish_badge(host, &mut self.last_badge, s.sid, &badge_text(profile, shown.as_deref()));
            self.panes.insert(
                s.sid,
                PaneGemini {
                    sid: s.sid,
                    worker: s.worker,
                    shell_pid: s.shell_pid,
                    root: s.root.clone(),
                    profile,
                    cwd: s.cwd.clone(),
                    session: facts.map(|f| f.session),
                    model: carried,
                },
            );
            let saw = switch_rules::Saw { sid: s.sid, gemini: s.gemini, profile, root: &s.root, written: self.sessions.written(s.gemini), refused_at };
            self.rules_saw(host, obs.session(s.sid), saw);
        }
        peer::publish(peers);
        self.cold_tick(host, &obs);
        self.allocate(host, mode, gather.seen, crate::plugins::claudecode::rooms::unix_now());
        self.rules_end(host, |sid| obs.sessions.iter().any(|s| s.entry.id == sid));
        // gemini left these panes: clear the badge this plugin set, and
        // only that one — another plugin may own the pane now.
        let gone: Vec<u64> = self.last_badge.keys().copied().filter(|sid| !self.panes.contains_key(sid)).collect();
        for sid in gone {
            self.last_badge.remove(&sid);
            let _ = host.set_pane_badge(sid, "");
        }
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
