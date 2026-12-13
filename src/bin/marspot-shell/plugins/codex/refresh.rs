//! Moving a pane whose codex is older than the installed one onto it.

use super::pane::refresh_op;
use super::rollout::codex_home;
use super::{update, CodexPlugin};
use crate::plugins::peerbus::{self, ThreadView};
use crate::plugins::{pidtree, pty_op, LogLevel, PluginHost};

impl CodexPlugin {
    /// Restart, at most one per tick and one at a time, a pane whose
    /// codex is older than the installed one (see `update`).
    pub(super) fn refresh_stale(&mut self, host: &dyn PluginHost, panes: &[(u64, pidtree::ProcId, Option<Vec<String>>)]) {
        let live = panes.iter().map(|(sid, codex, _)| (*sid, *codex)).collect();
        self.refresher.prune(&live);
        if panes.is_empty() || !marspot::settings::get().codex_follow_updates {
            return;
        }
        if self.refresher.busy.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let Some(home) = codex_home() else { return };
        let Some(installed) = update::installed_cli(&home) else { return };
        let threads = peerbus::threads();
        let dev = dev_threads(&home, panes);
        for (sid, codex, argv) in panes {
            let Some(running) = self.refresher.release_of(*codex) else { continue };
            if running >= installed {
                self.refresher.held.remove(sid);
                continue;
            }
            let view = dev.iter().find(|(id, _)| id == sid).map(|(_, view)| view)
                .or_else(|| threads.get(sid)).filter(|v| v.codex == *codex);
            // a pane's terminal is quiet when its status has settled back
            // from `Output` to the plain foreground job, and for how long
            let quiet_for = match host.pane_status(*sid) {
                Ok(Some(v)) if v.status == marspot_agent::state::PaneStatus::Busy(marspot_agent::state::BusyKind::ForegroundJob) => v.held,
                _ => std::time::Duration::ZERO,
            };
            let evidence = update::Evidence {
                tried: self.refresher.tried.get(sid) == Some(&installed),
                thread_known: view.is_some(),
                plain_argv: argv.as_deref().is_some_and(update::plain_argv),
                user_here: self.focused.map(|f| f == *sid),
                thread_idle: view.is_some_and(|v| v.idle),
                quiet_for,
            };
            if let Some(why) = update::hold_reason(&evidence) {
                if self.refresher.held.insert(*sid, why) != Some(why) {
                    host.log(LogLevel::Info, "refresh.held", &format!("pane {sid}: codex {running} < {installed}, held: {why}"));
                }
                continue;
            }
            let (Some(view), Some(pane)) = (view, self.panes.get(sid)) else { continue };
            self.refresher.tried.insert(*sid, installed);
            let cwd = pidtree::proc_cwd(codex.pid).map(|c| c.to_string_lossy().into_owned());
            let card = refresh_card(view, cwd.as_deref(), (&running.to_string(), &installed.to_string()));
            let Some(mut op) = refresh_op(pane, &view.home, &view.thread, cwd, installed).map(|op| op.card(card)) else {
                host.log(LogLevel::Warn, "refresh.no_command", &format!("pane {sid}: cannot build the resume line"));
                continue;
            };
            let sid = *sid;
            let view = view.clone();
            let thread = view.thread.clone();
            let check = confirm_thread(sid, view);
            let quit = op.steps.iter().position(|step| step.label == "terminate").expect("a refresh terminates the old process");
            op.steps.insert(quit, pty_op::Step::call(check).named("confirm_thread"));
            let busy = std::sync::Arc::clone(&self.refresher.busy);
            busy.store(true, std::sync::atomic::Ordering::Release);
            let op = op.on_end(std::sync::Arc::new(move |_| busy.store(false, std::sync::atomic::Ordering::Release)));
            host.log(LogLevel::Info, "refresh.start", &format!("pane {sid}: codex {running} → {installed}, thread {thread}"));
            if let Err(e) = host.submit_pty_op(sid, op) {
                self.refresher.busy.store(false, std::sync::atomic::Ordering::Release);
                host.log(LogLevel::Warn, "refresh.submit_failed", &format!("pane {sid}: {e}"));
            }
            return;
        }
    }
}

fn confirm_thread(sid: u64, view: ThreadView) -> pty_op::CallFn {
    std::sync::Arc::new(move || {
        let (codex, home, thread) = (view.codex, &view.home, &view.thread);
        let dev = || dev_threads(home, &[(sid, codex, None)]).iter().any(|(_, v)| v.thread == *thread);
        if peerbus::same_thread(sid, codex, home, thread) || dev() {
            return Ok(());
        }
        Err("the pane no longer has the confirmed Codex conversation".into())
    })
}

/// The card over a pane whose codex is brought back under the release
/// now installed.
fn refresh_card(view: &ThreadView, cwd: Option<&str>, (from, to): (&str, &str)) -> crate::plugins::pty_op::card::Card {
    use crate::plugins::pty_op::card::{Card, CardStep};
    use marspot::shell_proto::{BusyStepKind, BusyVerb, BusyWhy};
    let model = super::last_model::thread_model(&view.home, &view.thread);
    Card::new(BusyVerb::RefreshingCodex)
        .why(BusyWhy::CodexUpdate, from, to)
        .of("codex", model.as_deref(), cwd)
        .step(CardStep::with(BusyStepKind::QuitAgent, "codex", "terminate"))
        .step(CardStep::with(BusyStepKind::StartAgent, "codex", "resume"))
        .step(CardStep::with(BusyStepKind::ResumeConversation, crate::plugins::pty_op::card::conversation(&view.thread), "first_frame"))
}

/// Dev seam (`MARSPOT_DEV_CODEX_THREADS=<path>`): a file a test writes
/// `<sid> <thread>` lines into, each read as an idle thread of that
/// pane's codex.  A test's stand-in codex has no daemon for peerbus to
/// bind it against.  Unset in the installed app.
fn dev_threads(home: &std::path::Path, panes: &[(u64, pidtree::ProcId, Option<Vec<String>>)]) -> Vec<(u64, ThreadView)> {
    let Some(path) = std::env::var_os("MARSPOT_DEV_CODEX_THREADS") else { return Vec::new() };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (sid, thread) = l.trim().split_once(' ')?;
            let sid: u64 = sid.parse().ok()?;
            let (_, codex, _) = panes.iter().find(|(s, ..)| *s == sid)?;
            Some((sid, ThreadView { codex: *codex, home: home.to_path_buf(), thread: thread.trim().to_string(), idle: true, turn_running: false, ends: Default::default(), resume_unconfirmed_until: None }))
        })
        .collect()
}
