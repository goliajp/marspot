//! codex — the OpenAI CLI, given the same pane affordances claudecode
//! has (RFC-008).
//!
//! Deliberately NOT a copy of `claudecode.rs`.  What the two agents
//! share is already parameterised: the pane→process binding takes a
//! predicate (`looks_like_*`), badges go through `PluginHost`, and the
//! registry dispatches to whoever claims a session.  So this plugin
//! supplies the parts that genuinely differ — how to recognise the
//! process, and what its badge says — and inherits the rest.
//!
//! What is deliberately absent for now: claudecode's profile-cycle
//! (SIGTERM, await-quiet, relaunch with `--resume`) leans on claude's
//! session-resume semantics, and codex's equivalent has not been
//! established.  Guessing at it would put a plugin in a position to
//! kill the user's agent mid-task.

mod account;
mod alloc;
mod alloc_decide;
mod alloc_model_cost;
mod alloc_per_point;
mod alloc_rebuild;
mod alloc_rollout;
mod alloc_wallet;
mod auto_switch;
mod auto_switch_wire;
mod credit_lots;
mod credit_scan;
mod credit_scan_progress;
#[cfg(test)]
mod alloc_wallet_tests;
#[cfg(test)]
mod alloc_tests;
#[cfg(test)]
mod alloc_watch_tests;
mod alloc_wire;
#[cfg(test)]
mod alloc_wire_tests;
mod badge;
mod cold_record;
mod credits;
mod cold_restore;
mod declare;
pub(crate) mod document_links;
mod detect;
pub(in crate::plugins) mod pane;
pub(in crate::plugins) mod context;
mod hand_off;
mod installer;
pub(in crate::plugins) mod last_model;
mod refresh;
pub(crate) mod reset_claim;
mod rollout;
mod stop_paying;
mod stop_paying_timed;
mod stop_paying_wire;
#[cfg(test)]
mod stop_paying_tests;
#[cfg(test)]
mod stop_paying_retry_tests;
mod menu;
mod switch;
mod switch_rules;
mod switch_words;
mod update;
#[cfg(test)]
mod front_tests;
#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod switch_tests;
#[cfg(test)]
mod first_frame_tests;
#[cfg(test)]
pub(crate) mod standin_support_tests;
#[cfg(test)]
mod quit_first_l3_tests;
pub(crate) use credit_scan::account_of as account_id_of;
pub(in crate::plugins) use credits::{Pays, Spendable, wallet, week_read_at, would_pay};
pub(in crate::plugins) use stop_paying::FRESH_S;
#[cfg(test)]
pub(in crate::plugins) use credits::spendable;
pub(crate) use update::{install as install_cli, installed_cli, path_with_local_bin, tail};

use marspot_term::id_hash::{IdMap, IdSet};
use super::{LogLevel, Plugin, PluginError, PluginHost, PluginMetadata, PLUGIN_API_VERSION};
use crate::plugins::{handoff, pidtree};

use badge::badge_text;
use pane::{home_from, profile_from, PaneCodex};
use rollout::{codex_home, read_model_and_effort, RolloutIndex};

pub(crate) use {pane::{argv_thread_id, home_of, profile_dirs}, rollout::newest_rollout_for_cwd};
pub use detect::looks_like_codex;
pub(crate) use detect::pane_codex;

pub struct CodexPlugin {
    initialised: bool,
    /// Last badge published per session, so an unchanged scan does not
    /// republish — a badge write invalidates the pane's render cache.
    last_badge: IdMap<u64, String>,
    rollouts: RolloutIndex,
    /// What each codex pane is running, for the badge menu.
    panes: IdMap<u64, PaneCodex>,
    /// `CODEX_HOME` of each codex process, read once per process.
    env: crate::observe::EnvCache,
    follower: update::Follower,
    refresher: update::Refresher,
    /// The pane with the cursor; None until marspot has said.
    focused: Option<u64>,
    switches: switch::Switches,
    paying: stop_paying::StopPaying,
    alloc: alloc_wire::AllocPass,
    auto: auto_switch_wire::AutoSwitch,
    /// The codex processes seen in front of panes, for `launch.observed`.
    seen: crate::plugins::launches::Seen,
    cold: cold_restore::Cold,
    guard: crate::plugins::switch_guard::Guard,
}

impl CodexPlugin {
    pub fn new() -> Self {
        Self {
            initialised: false,
            last_badge: IdMap::default(),
            rollouts: RolloutIndex::default(),
            panes: IdMap::default(),
            env: crate::observe::EnvCache::default(),
            follower: update::Follower::default(),
            refresher: update::Refresher::default(),
            focused: None,
            switches: Default::default(),
            paying: Default::default(),
            alloc: Default::default(),
            auto: Default::default(),
            seen: Default::default(),
            cold: Default::default(),
            guard: crate::plugins::switch_guard::Guard::new("codex"),
        }
    }
}

impl Default for CodexPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CodexPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: "codex",
            api_version: PLUGIN_API_VERSION,
            // Matches claudecode's cadence.  The badge only moves when
            // the user changes model or effort, so anything faster
            // would be spending CPU to watch a file that rarely moves.
            tick_interval_ms: 2000,
        }
    }

    fn init(&mut self, host: &dyn PluginHost) -> Result<(), PluginError> {
        self.load_last_bound(host);
        self.guard.load(host, alloc::events_dir(&marspot::paths::state_root()));
        self.initialised = true;
        Ok(())
    }

    fn on_pane_focused(&mut self, _host: &dyn PluginHost, shelld_session_id: u64) {
        self.focused = Some(shelld_session_id);
    }

    /// Right-click on the badge: pick the account profile (`menu`).
    fn pane_badge_menu(&mut self, host: &dyn PluginHost, shelld_session_id: u64) -> Vec<marspot::shell_proto::PaneBadgeMenuItem> {
        self.menu_rows(host, shelld_session_id)
    }

    fn on_pane_badge_menu_action(
        &mut self,
        host: &dyn PluginHost,
        shelld_session_id: u64,
        tag: u32,
    ) {
        // every plugin hears every pick; only codex's own rows are read
        let profile = match handoff::parse_tag(handoff::Agent::Codex, tag) {
            None => return,
            Some(handoff::Pick::HandOff(to, n)) => {
                if self.panes.contains_key(&shelld_session_id) {
                    self.hand_off(host, shelld_session_id, to, n);
                }
                return;
            }
            Some(handoff::Pick::Profile(n)) => n,
        };
        let Some((_, dir)) = profile_dirs().into_iter().find(|(n, _)| *n == profile) else {
            // The profile went away between the menu opening and the
            // click.  Say so: silently doing nothing is the failure
            // shape this codebase keeps having to dig out again.
            host.log(LogLevel::Warn, "profile.gone", &format!("profile {profile} no longer exists; not switching"));
            return;
        };
        self.switch_profile(host, shelld_session_id, profile, dir);
    }

    /// With no codex in a pane and no badge left to clear, a tick does
    /// only what the CLI follower has due; a codex starting in a pane
    /// changes what the observer sees, and its knock brings the tick.
    fn tick_due(&self) -> super::TickDue {
        if !self.initialised {
            return super::TickDue::Event;
        }
        let obs = crate::observe::shared().latest();
        if !self.last_badge.is_empty() || !self.panes.is_empty() || obs.live().any(|s| pane_codex(s).is_some()) || self.cold_pending(&obs) {
            return super::TickDue::Cadence;
        }
        self.follower.due_at().map_or(super::TickDue::Cadence, super::TickDue::At)
    }

    fn tick(&mut self, host: &dyn PluginHost) {
        if !self.initialised {
            return;
        }
        // The observer's view, up to its interval old; this runs on the
        // main thread, which must not walk the process table.  With no
        // codex anywhere and none left to clear there is nothing to do.
        crate::plugins::handoff::launch_flags::note(&crate::observe::shared().latest(), crate::plugins::handoff::Agent::Codex, pane_codex);
        self.follow_switches(host);
        self.rules_inbox(host);
        let obs = crate::observe::shared().latest();
        self.env.prune(&obs);
        // the CLI follows the daemon whether or not a pane runs codex
        if let Some(home) = codex_home() {
            self.follower.tick(&home);
        }
        let live = |sid: u64| obs.sessions.iter().any(|s| s.entry.id == sid);
        if self.last_badge.is_empty() && !obs.live().any(|s| pane_codex(s).is_some()) {
            self.cold_tick(host, &obs, &[], &IdSet::default());
            self.seen.end_pass(live);
            self.rules_end(host, live);
            self.refresh_stale(host, &[]);
            return;
        }
        let Some(home) = codex_home() else { return };
        self.rollouts.begin_tick();
        // The global config is the FALLBACK, not the answer: it says
        // what a fresh codex would start with.  Each pane's own
        // session is asked below.
        let (cfg_model, cfg_effort) = read_model_and_effort(&home);
        let mut codex_panes = Vec::new();
        let mut alloc_seen = Vec::new();
        let mut threads_bound = Vec::new();
        let mut with_codex = IdSet::default();
        let mut running = Vec::new();
        let views = crate::plugins::peerbus::threads();

        // Sessions come from the registry, not from pane indices: a
        // pane index is a position in a layout that moves when panes
        // are dragged or closed, while the session id is what a badge
        // is addressed to.  claudecode's scan reads the same source.
        for s in &obs.sessions {
            let sid = s.entry.id;
            let shell = s.entry.shell_child_pid;
            if shell <= 0 {
                continue;
            }
            let codex = pane_codex(s);
            let codex_id = codex.map(|p| p.row.id());
            let codex_pid = codex_id.map(|id| id.pid);
            let has_codex = codex_pid.is_some();
            // one read per process: its environment does not change
            let codex_env = codex.map(|p| self.env.value(&p.row, "CODEX_HOME"));
            let pane_home = codex_env.clone().and_then(home_from).unwrap_or_else(|| home.clone());
            let view = views.get(&sid).filter(|v| Some(v.codex) == codex_id);
            let conflict = codex_id.and_then(|id| crate::plugins::peerbus::conflicting_thread(sid, id));
            let thread = if conflict.is_some() {
                None
            } else {
                view.map(|v| (v.thread.as_str(), v.home.as_path())).or_else(|| {
                    let p = codex?;
                    let env_read = codex_env.as_ref().is_some_and(Option::is_some)
                        || self.env.value(&p.row, "HOME").is_some();
                    let thread = env_read.then(|| cold_record::argv_thread(p.argv.as_deref()?)).flatten()?;
                    Some((thread, pane_home.as_path()))
                }).filter(|(thread, _)| codex_id.is_some_and(|id| crate::plugins::peerbus::claim_agrees(sid, id, thread)))
            };
            let facts_home = thread.map_or(pane_home.as_path(), |(_, home)| home);
            let (pane_model, pane_effort) = if facts_home == home {
                (cfg_model.clone(), cfg_effort.clone())
            } else {
                read_model_and_effort(facts_home)
            };
            let cwd = codex_pid.and_then(pidtree::proc_cwd).map(|c| c.to_string_lossy().into_owned());
            let facts = self.rollouts.facts_for_pane(facts_home, cwd.as_deref(), thread.map(|(t, _)| t));
            let thread_model = thread.and_then(|_| facts.as_ref()?.model.clone());
            let (model, effort) = match facts {
                Some(f) => (
                    f.model.or_else(|| pane_model.clone()),
                    f.effort.or_else(|| pane_effort.clone()),
                ),
                None => (pane_model, pane_effort),
            };
            let profile = codex_env.and_then(profile_from);
            let text = self.hinted(sid, badge_text(profile, model.as_deref(), effort.as_deref()));
            if codex.is_some() && let Some(m) = &model {
                running.push((sid, m.clone()));
            }
            if let Some(p) = codex {
                with_codex.insert(sid);
                let open = thread.or(conflict.as_deref().map(|t| (t, pane_home.as_path())));
                if let Some((thread, home)) = open
                    && let Some(home) = home.to_str()
                {
                    threads_bound.push(cold_restore::Bound {
                        sid, thread: thread.to_string(), home: home.to_string(), cwd: cwd.clone(), model: thread_model,
                        recordable: conflict.is_none(),
                    });
                }
                codex_panes.push((sid, p.row.id(), p.argv.as_deref().map(<[String]>::to_vec)));
                alloc_seen.push(alloc_wire::Seen::new(sid, p, &pane_home, cwd.clone(), &self.rollouts, model.clone(), profile));
            }
            if let Some(id) = codex_id {
                let account = crate::plugins::launches::account_of_home(codex.and_then(|p| self.env.value(&p.row, "CODEX_HOME")).as_deref());
                let source = self.seen.saw(sid, "codex", id, &account, crate::plugins::pty_op::locks::held_since(sid).is_some() || self.switches.moving(sid));
                self.rules_saw(host, s, (sid, id), profile, &pane_home, source);
                self.panes.insert(
                    sid,
                    PaneCodex {
                        sid,
                        codex: id,
                        shell_pid: shell,
                        profile,
                        argv: codex.and_then(|p| p.argv.as_deref()).map(<[String]>::to_vec),
                    },
                );
            } else {
                self.panes.remove(&sid);
            }
            declare::declare(host, &mut self.last_badge, sid, has_codex, &text);
        }
        crate::agentsvc::looks::running_models(marspot_term::agent::AgentKind::Codex, running.iter().map(|(sid, m)| (*sid, m.as_str())));
        self.cold_tick(host, &obs, &threads_bound, &with_codex);
        self.seen.end_pass(live);
        self.refresh_stale(host, &codex_panes);
        let credit = self.alloc.run(host, &alloc_seen, &obs);
        self.stop_paying(host, credit, |sid, codex| views.get(&sid).filter(|v| v.codex == codex).map(|v| v.idle));
        let wants = self.alloc.take_wants();
        self.auto_switch(host, wants, crate::plugins::claudecode::rooms::unix_now());
        self.rules_end(host, live);
        super::helpers::used::look_at_codex();
    }
}

