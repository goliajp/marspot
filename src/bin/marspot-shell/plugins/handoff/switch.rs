//! Moving a pane from one agent to another: the script that does it.
//!
//! The order is the design (RFC-009): the document is written BEFORE
//! anything is killed, on a thread, so a history that cannot be read
//! costs a failed switch and not the user's running agent; and the
//! ledger records the sessions once the target is up. It advances the
//! history position after the handoff message is sent.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::ledger::{self, Ledger, Side};
use super::transcript::Agent;
#[cfg(test)]
use super::transcript;
use super::menu::target_name;
use super::{carried, history, launch_line};
use crate::plugins::pty_op::{self, PtyOp, Step};
use crate::plugins::{claudecode, codex, gemini, helpers, kimi, peerbus, pidtree};

#[path = "switch_prepare.rs"]
mod preparation;
#[path = "switch_screen.rs"]
mod screen;
use preparation::{Outcome, codex_source_agrees, prepare};
#[cfg(test)]
use preparation::{history_of, prepare_in, source_agrees};

/// The agent a pane is leaving.
#[derive(Debug, Clone)]
pub struct Leaving {
    pub agent: Agent,
    /// The process taken down: named by pid and start time, so the
    /// switch stops this one and never a process that took its pid.
    pub proc: marspot_proc::ProcId,
    pub shell_pid: i32,
    /// `CLAUDE_CONFIG_DIR` / `CODEX_HOME` / `GEMINI_CLI_HOME` / `KIMI_CODE_HOME` it runs under.
    pub home: PathBuf,
    /// The session, when the plugin knows it (claude's binding does;
    /// codex's can be found on the job thread).
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    /// The pane was told its account was nearly out and to keep
    /// working, so the receiver is asked to go on with the task rather
    /// than to wait for an instruction.
    pub go_on: bool,
    /// The person asked for it from the pane's menu: the new agent is
    /// then held where they put it (`handed`).
    pub asked: bool,
}

/// The session the pane already has with `to`, if it can be resumed
/// from `to_home`.  gemini keeps sessions per project, so one of its
/// sessions is resumable only from the directory the line is typed in.
fn resumable(ledger: &Ledger, to: Agent, to_home: &Path, shell_cwd: Option<&str>) -> Option<String> {
    let side = ledger.side(to)?;
    let found = match to {
        Agent::Claude => history::claude_transcript(to_home, &side.id),
        Agent::Codex => history::codex_rollout(to_home, &side.id),
        Agent::Gemini => gemini::session_by_id(&gemini::config_dir(to_home), shell_cwd?, &side.id),
        Agent::Kimi => kimi::wire_of(to_home, &side.id),
    };
    found.map(|_| side.id.clone())
}

/// The kimi session a move of pane `sid` to the kimi home `to_home`
/// resumes, as [`switch_op`] picks it; None for a new one.
pub fn kimi_resume(sid: u64, to_home: &Path) -> Option<String> {
    resumable(&Ledger::load(&ledger::dir(), sid), Agent::Kimi, to_home, None)
}

/// The file [`kimi_resume`] reads pane `sid`'s sessions from.
pub fn kimi_resume_ledger(sid: u64) -> PathBuf {
    ledger::ledger_path(&ledger::dir(), sid)
}

/// The line that starts `to`.  `gemini_model` is what the gemini
/// session being resumed was set to when the pane left it.
#[cfg(test)]
fn command(to: Agent, to_home: &Path, resume: Option<&str>, gemini_model: Option<&str>) -> Option<Vec<u8>> {
    command_with(to, to_home, resume, gemini_model, &[])
}

/// As [`command`], with the flags the pane keeps for `to`.
fn command_with(to: Agent, to_home: &Path, resume: Option<&str>, gemini_model: Option<&str>, flags: &[String]) -> Option<Vec<u8>> {
    let resume = resume.map_or(launch_line::Resume::New, launch_line::Resume::Id);
    let model = launch_line::model_for(to, to_home, resume, gemini_model);
    let l = launch_line::Launch { resume, model: model.as_deref(), flags };
    launch_line::agent_command(to, to_home, &l)?.clear_screen_first(true).to_bytes()
}

/// How long reading the history may take.  A 1.1 GB rollout is real;
/// the reader starts at the last compaction, which bounds it well
/// below that, and this is the ceiling for when it does not.
const PREPARE_TIMEOUT: Duration = Duration::from_secs(60);

/// The whole switch as one scripted op.  `None` when the target's
/// command line cannot be built safely.
pub fn switch_op(sid: u64, leaving: Leaving, to: Agent, to_profile: u8, to_home: PathBuf) -> Option<PtyOp> {
    let dir = ledger::dir();
    let ledger = Ledger::load(&dir, sid);
    let shell_cwd = matches!(to, Agent::Gemini | Agent::Claude).then(|| pidtree::proc_cwd(leaving.shell_pid)).flatten();
    let start_dir = shell_cwd.clone();
    let shell_cwd = shell_cwd.as_deref().filter(|_| to == Agent::Gemini).and_then(Path::to_str);
    let resume = resumable(&ledger, to, &to_home, shell_cwd);
    let gemini_model =
        resume.as_deref().filter(|_| to == Agent::Gemini).and_then(|id| carried::gemini_model(&dir, sid, id));
    let flags = super::launch_flags::for_start(Some(sid), to, leaving.cwd.as_deref());
    let line = command_with(to, &to_home, resume.as_deref(), gemini_model.as_deref(), &flags.words())?;

    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let claude = (to == Agent::Claude).then(|| screen::claude_start(&home, sid, &leaving, to_profile, &to_home, start_dir.as_deref()));
    let copy = claude.as_ref().and_then(|start| claudecode::handoff_trace(start, resume.as_deref()));
    let doc = ledger::doc_path(&dir, sid);

    // What the person was typing, carried across the switch.
    let held = pty_op::Job::new();

    let job = pty_op::Job::new();
    let pending = Arc::new(Mutex::new(None));
    {
        let (j, pending, dir, leaving, resume, ledger) =
            (Arc::clone(&job), Arc::clone(&pending), dir.clone(), leaving.clone(), resume.clone(), ledger.clone());
        let spawned = marspot_term::threads::Builder::new().name("handoff".into()).spawn(move || {
            let from = helpers::leaving(sid).or_else(|| leaving.session_id.clone());
            let moved = helpers::Moved { pane: sid, from, left: leaving.proc, resumed: resume.clone() };
            let r = prepare(sid, &dir, &leaving, to, resume.as_deref(), &ledger);
            j.finish(r.map(|mut o| {
                let message = o.message.take();
                *pending.lock().unwrap() = Some((o, moved));
                message
            }));
        });
        if let Err(e) = spawned {
            job.finish(Err(format!("spawn: {e}")));
        }
    }
    let predicate = match to {
        Agent::Claude => claudecode::looks_like_claudecode,
        Agent::Codex => codex::looks_like_codex,
        Agent::Gemini => gemini::looks_like_gemini,
        Agent::Kimi => kimi::looks_like_kimi,
    };
    let by_hand = (leaving.asked && to != leaving.agent).then_some(to_profile);
    let shell_pid = leaving.shell_pid;
    let source = leaving.agent;
    let confirm: pty_op::CallFn = {
        let (leaving, pending) = (leaving.clone(), Arc::clone(&pending));
        Arc::new(move || {
            if source == Agent::Codex {
                let prepared = pending.lock().unwrap();
                let read = prepared.as_ref().and_then(|(outcome, _)| outcome.source_id.as_deref());
                if !codex_source_agrees(sid, &leaving, read) {
                    return Err("the pane no longer has the confirmed Codex conversation".into());
                }
            }
            if to == Agent::Codex && resume.as_ref().is_some_and(|id| peerbus::thread_claimed_elsewhere(sid, id)) {
                return Err("another pane is already using the Codex conversation this handoff would resume".into());
            }
            Ok(())
        })
    };
    let submitted = Arc::new(Mutex::new(None::<Ledger>));
    let record_target: pty_op::CallFn = {
        let (dir, job, submitted, copy, to_home) = (dir.clone(), Arc::clone(&job), Arc::clone(&submitted), copy.clone(), to_home.clone());
        Arc::new(move || {
            if let Some(profile) = by_hand {
                super::handed::handed(super::handed::Handed { sid, to, profile, at: claudecode::rooms::unix_now() });
            }
            let Some((Outcome { mut next, .. }, mut moved)) = pending.lock().unwrap().take() else { return Ok(()) };
            if let Some(id) = screen::follow_copy(&mut next, copy.as_ref(), &to_home) {
                moved.resumed = Some(id);
            }
            helpers::moved(moved, shell_pid, predicate);
            let mut started: Ledger = next.clone();
            if job.text().is_some() {
                if let Some(side) = started.side(source).cloned() {
                    started.set(source, Some(Side { offset: ledger.watermark(source, &side.id), ..side }));
                }
                *submitted.lock().unwrap() = Some(next);
            }
            started.save(&dir, sid).map_err(|e| format!("ledger: {e}"))
        })
    };
    let commit: pty_op::CallFn = Arc::new(move || {
        if let Some(next) = submitted.lock().unwrap().take() {
            next.save(&dir, sid).map_err(|e| format!("ledger: {e}"))?;
        }
        Ok(())
    });
    let op = flags.op(
        PtyOp::new("handoff.switch")
            .hold_screen(true)
            .badge(format!("→ {}", target_name(to, to_profile)))
            .card(handoff_card(&leaving, &target_name(to, to_profile)))
            // Read before the agent is taken down. Without this the
            // handoff text pastes onto the end of whatever the person
            // had typed and the two go as one prompt -- their sentence
            // with the handover stapled on.
            .step(Step::capture_composer(Arc::clone(&held)))
            .step(Step::settle(Duration::from_millis(250)).named("hold_settle"))
            .step(Step::await_job(Arc::clone(&job)).timeout(PREPARE_TIMEOUT).named("write_handoff"))
            .step(Step::call(confirm).named("confirm_thread"))
            .step(
                Step::terminate(leaving.proc, libc::SIGTERM)
                    .escalate_after(Duration::from_secs(3), libc::SIGKILL),
            )
            .shell_line(leaving.shell_pid, line, "start_target")
            // Counted from the moment the line is typed, not from when
            // the process shows up: an agent that paints its whole
            // first frame in the gap between the two would otherwise
            // leave nothing to count, and the wait would run out on a
            // screen that finished drawing long ago.  A first frame is
            // kilobytes; the echoed command line is a few hundred bytes.
            //
            // Unless the agent starts on a new conversation: its whole
            // first screen is a banner and an input box, under the
            // floor, and the wait ran out on a claude that had been
            // ready for half a minute (2026-11-10, codex to claude).
            // The line clears the screen before it starts the agent, so
            // an input box on it is the new agent's, and is enough.
            .step(
                Step::await_quiet(Duration::from_millis(1500))
                    .after_bytes(2048)
                    .or_composer()
                    .timeout(Duration::from_secs(30))
                    // no or_drawn_late here: a late frame would commit the
                    // ledger past turns it never typed, losing them
                    .named("first_frame"),
            )
            // Then make sure what drew is the agent, before typing at it.
            .step(Step::await_process(leaving.shell_pid, predicate).timeout(Duration::from_secs(5)))
            .step(Step::call(record_target).named("record_target"))
            // nothing typed into a question: claude asking which account
            // to go on as had Enter choose "Exit Claude Code"
            .step(screen::at_box(to, doc.clone(), "box_before_paste"))
            .step(Step::paste_job(job).skip_if_empty(3).named("hand_over"))
            .step(Step::settle(Duration::from_millis(300)).named("paste_settle"))
            .step(screen::at_box(to, doc, "box_before_submit"))
            .step(Step::send(b"\r".to_vec()).named("submit"))
            .step(Step::call(commit).named("commit_ledger"))
            // The handover has gone; their half-written line comes
            // back to the new agent's composer, unsent.
            .step(Step::restore_composer(held)),
    )?;
    Some(match claude {
        Some(start) => screen::arm_claude(op, start, copy),
        None => op,
    })
}

/// The card over a pane whose conversation goes to `target` (agent and
/// account, as the badge names it).
fn handoff_card(leaving: &Leaving, target: &str) -> pty_op::card::Card {
    use marspot::shell_proto::{BusyStepKind, BusyVerb, BusyWhy};
    use pty_op::card::{Card, CardStep};
    Card::new(BusyVerb::SwitchingAccount)
        .why(BusyWhy::AccountAsked, "", target)
        .of(leaving.agent.key(), None, leaving.cwd.as_deref())
        .step(CardStep::with(BusyStepKind::QuitAgent, leaving.agent.key(), "capture_composer"))
        .step(CardStep::with(BusyStepKind::StartAgent, target, "start_target"))
        .step(CardStep::new(BusyStepKind::FirstScreen, "first_frame"))
        .step(CardStep::new(BusyStepKind::HandTask, "hand_over"))
}

#[cfg(test)]
#[path = "switch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "switch_screen_tests.rs"]
mod screen_tests;

#[cfg(test)]
#[path = "switch_screen_agents_tests.rs"]
mod screen_agents_tests;
