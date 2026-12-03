//! What one scan hands the tick.

use marspot_term::id_hash::IdMap;
use std::time::SystemTime;

use super::*;

/// What the scan keeps per process and per file between passes.
#[derive(Default)]
pub(super) struct ScanCaches {
    pub(super) env: crate::observe::EnvCache,
    pub(super) tails: super::transcript::TailCache,
    pub(super) profiles: super::profiles::ProfileCache,
    /// Per pane: the processes under its claude last reported as work,
    /// so the log says when that set changes and not every pass.
    pub(super) work: IdMap<u64, Vec<String>>,
    pub(super) tokens: super::pane_tokens::TokenCache,
    pub(super) trends: super::burn::TrendCache,
}

pub(super) struct ScanResult {
    /// `shelld_session_id → badge string ("P<n> <uuid>")`.  Replaces
    /// `last_mapping` on the main side every time it arrives.
    pub(super) new_mapping: IdMap<u64, String>,
    /// `shelld_session_id → what cc is doing there`.  Reported to the
    /// shell, which folds it into the pane's state machine.
    pub(super) new_activity: IdMap<u64, CcActivity>,
    /// `shelld_session_id → the model it is working in`, short token
    /// (`fable-5`, `opus-5-5`).
    ///
    /// The badge already carries this for display. The quota chooser
    /// needs it as a fact: some projects can only run on Fable, and
    /// Fable has a cap of its own on top of the account's windows, so
    /// moving such a pane to an account with a fresh week but a spent
    /// Fable moves it nowhere.
    pub(super) new_models: IdMap<u64, String>,
    /// `shelld_session_id → (claude subtree CPU ns, sampled at)`.
    /// Taken in the same pass as the bindings so the idle policy
    /// compares like with like.
    pub(super) new_cpu: IdMap<u64, (u64, SystemTime)>,
    /// `shelld_session_id → (work of its own running, waiting on its
    /// own timer)`.  Both are vetoes on reclamation that the clock and
    /// the CPU sample cannot see.
    pub(super) new_vetoes: IdMap<u64, (bool, bool)>,
    /// When this scan's facts were gathered.  A dormant record newer
    /// than this must not be judged by it — see `DormantRecord`.
    pub(super) scanned_at: SystemTime,
    /// Every live session the scan looked at, bound or not.  The ones
    /// missing from `new_activity` get reported as `Absent` — "claude
    /// is not in this pane" is an answer the machine needs, and it
    /// cannot be inferred from a missing key (that could equally mean
    /// the scan never ran).
    pub(super) sessions_seen: Vec<u64>,
    /// `shelld_session_id → BindMeta`.  Drives `on_pane_badge_click`'s
    /// profile-cycle dispatch on the main side.
    pub(super) new_meta: IdMap<u64, BindMeta>,
    /// Log lines the worker wanted to emit but can't (host is main-
    /// thread-only).  `tick` replays them through `host.log`.  Stays
    /// near-empty in steady state — only transitions add lines.
    pub(super) log_lines: Vec<(LogLevel, &'static str, String)>,
    /// Every `~/.claude-profile-N` with its account address, read here
    /// so the main thread's quota sweep does not touch the disk.
    pub(super) profiles: Vec<(u8, Option<String>)>,
    /// The usage feed as this pass read it; None when there is none.
    pub(super) usage: Option<marspot::cc_usage::CcUsage>,
    /// Each bound pane's model and effort as its status-line hook last
    /// pushed them, else its transcript's model (`bound_choice`), by pane.
    pub(super) choices: IdMap<u64, CliChoice>,
    /// Per pane: the quota refusal its newest background-agent report
    /// ended on, when that agent was refused under this claude.
    pub(super) agent_refused: IdMap<u64, quota::Refusal>,
    /// Per pane: the newest request for Fable that was refused under
    /// its claude, its own or a background agent's.
    pub(super) fable_refused: IdMap<u64, super::fable_need::Ask>,
    /// Per pane: since when its claude has been in a login flow, and
    /// what showed it (`records`, `process`) and when it ended, if it has.
    pub(super) logins: IdMap<u64, (i64, &'static str, Option<i64>)>,
    /// Per pane: when its claude last finished a turn a person started.
    pub(super) turns_done: IdMap<u64, i64>,
    /// Which live sessions are helpers or have helpers, from the
    /// registry this pass read.
    pub(super) helpers: super::with_helpers::HelperRoles,
    /// Per pane: what its responses of the last ninety minutes weighed,
    /// in input-token equivalents.
    pub(super) pane_tokens: IdMap<u64, f64>,
    /// Every account window's speed, from the readings the scan keeps.
    pub(super) speeds: super::burn::Speeds,
    /// The allocation core's view of this scan, filled in by the worker
    /// after the scan; `None` when there was no feed.
    pub(super) alloc: Option<super::allocation_view::View>,
    /// The planner's switches for the main thread to make this scan, and
    /// whether its executor is live (today's rule then makes no move to
    /// save lapsing quota).
    pub(super) plan_orders: Vec<super::allocation_exec::Order>,
    pub(super) plan_live: bool,
    /// The worker's number of this scan, said back once acted on.
    pub(super) scan: u64,
    /// The switches the day's caps leave the pass that acts on this scan,
    /// counted when it was handed over; every switch the pass makes draws
    /// on it.
    pub(super) day_left: marspot_agent::sched::drive::day::DayLeft,
}

impl ScanResult {
    /// The panes the account rules may touch: all but a reset claim's,
    /// which the claim is typing into.
    pub(super) fn ordinary(&self) -> impl Iterator<Item = (&u64, &BindMeta)> {
        self.new_meta.iter().filter(|(sid, _)| !self.helpers.is_reset_claim(**sid))
    }

    /// Each pane's account and whether it rests, for a reset claim that
    /// waits until every pane on its account does.
    pub(super) fn publish_resting(&self) {
        let resting = |sid: &u64| matches!(self.new_activity.get(sid), Some(CcActivity::AwaitingUser));
        crate::agentsvc::accounts::reset::idle::publish("claude", self.ordinary().map(|(sid, m)| (m.profile_num, resting(sid))));
    }
}

/// The files the quota sweep judges by besides the bindings: the usage
/// feed and each bound pane's pushed choice.  Read on the scan thread,
/// so the tick that acts on them waits on no disk (2026-11-10: the
/// sweep, reading these itself, held the shell's main thread for up to
/// 1.8 s while the machine was busy).
pub(super) fn quota_inputs(
    meta: &IdMap<u64, BindMeta>,
) -> (Option<marspot::cc_usage::CcUsage>, IdMap<u64, CliChoice>) {
    let choices = meta.iter().map(|(sid, m)| (*sid, super::launch_model::bound_choice(m))).collect();
    let usage = marspot::cc_usage::read();
    // the shared accounts directory, read and written here for the same reason
    super::quota::helper_pick::leases::on_scan(usage.as_ref());
    (usage, choices)
}
