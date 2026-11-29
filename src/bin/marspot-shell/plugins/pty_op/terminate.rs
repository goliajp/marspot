//! Taking a program down: the program's own quit first when the script
//! names one, then the signal, then the escalation.
//!
//! A program that ends itself puts the terminal back the way it found
//! it; one ended by a signal may leave it raw, and one that catches the
//! signal and exits non-zero does the same.  So the quit is asked for
//! first, and the signal is what happens when it does not take.
//!
//! The keys are only typed at a program that reads them as keys: with
//! the terminal's ISIG on, the line discipline turns a Ctrl-C into a
//! SIGINT to the whole foreground group instead (a program still
//! starting, already exiting, or one that has handed the terminal to an
//! editor).  And not at a program its script knows to be busy, where
//! they end nothing and only spend the wait.

use std::time::Duration;

use marspot::pidtree::{ProcId, SignalError};

use super::exit_watch::{self, ExitWatch};
use super::{front, OpOutcome, OpRunner, Step, StepKind, Typed};
use crate::plugins::{LogLevel, PaneSessionHost};

/// Whether pane `sid`'s program `target` is busy with work the quit keys
/// would not end.
pub type BusyFn = fn(sid: u64, target: ProcId) -> bool;

/// Keys that make a program end itself, typed before any signal.
#[derive(Clone, Debug)]
pub struct QuitFirst {
    /// The shell the program is a job of: the keys go out only while
    /// that program holds this shell's terminal.
    pub shell: i32,
    pub keys: Vec<u8>,
    /// How long the program has to exit before the signal goes.
    pub wait: Duration,
    /// Asked right before the keys; busy means the signal goes at once.
    pub busy: Option<BusyFn>,
}

impl Step {
    /// Type `keys` at the program first and give it `wait` to exit; the
    /// signal and its escalation follow only if it is still there.
    pub fn quit_first(mut self, shell: i32, keys: Vec<u8>, wait: Duration) -> Self {
        if let StepKind::Terminate { quit, .. } = &mut self.kind {
            *quit = Some(QuitFirst { shell, keys, wait, busy: None });
            self.timeout = self.timeout.map(|t| t + wait);
        }
        self
    }

    /// Skip the quit keys when `busy` says so at the moment they would go.
    pub fn quit_unless_busy(mut self, busy: BusyFn) -> Self {
        if let StepKind::Terminate { quit: Some(q), .. } = &mut self.kind {
            q.busy = Some(busy);
        }
        self
    }
}

/// What became of the quit keys.
enum Asked {
    /// Typed, this long after the step began.
    Typed(Duration),
    /// Not typed, on purpose: `isig`, `tty_unknown` or `busy`.
    Skipped(&'static str),
    /// Not typed: the program was not the one holding the terminal.
    NotInFront(String),
    /// The script named no keys.
    NoKeys,
}

/// How far the terminate step at `step` has got.
pub(super) struct Ending {
    step: usize,
    asked: Asked,
    /// When the signal went out; and whether the escalation has.
    signalled: Option<Duration>,
    escalated: bool,
    watch: Option<ExitWatch>,
    /// When the program was first seen gone.
    gone_at: Option<Duration>,
}

/// How long a program seen gone may take to have its exit queued: the
/// process table can drop it a moment before the kernel posts the exit.
const STATUS_GRACE: Duration = Duration::from_millis(250);

/// What a step's signal was, as the log's path field names it.
fn signal_word(sig: i32) -> String {
    match sig {
        libc::SIGTERM => "sigterm".into(),
        libc::SIGKILL => "sigkill".into(),
        libc::SIGHUP => "sighup".into(),
        libc::SIGINT => "sigint".into(),
        n => format!("signal{n}"),
    }
}

impl OpRunner {
    /// One tick of a terminate step; `true` once the program is gone.
    pub(super) fn run_terminate(&mut self, host: &dyn PaneSessionHost, step: &Step, elapsed: Duration) -> bool {
        let StepKind::Terminate { target, signal, escalate, quit } = &step.kind else { return true };
        let (target, signal, escalate, quit, label) = (*target, *signal, *escalate, quit.as_ref(), step.label);
        if !matches!(&self.ending, Some(e) if e.step == self.at) {
            let watch = self.env.watch_exit(target);
            let asked = match quit {
                Some(q) => self.ask_to_quit(host, target, q, elapsed),
                None => Asked::NoKeys,
            };
            self.ending = Some(Ending { step: self.at, asked, signalled: None, escalated: false, watch, gone_at: None });
        }
        let Some(e) = self.ending.as_mut() else { return true };
        if e.gone_at.is_some() {
            return self.when_status_known(host, signal, escalate, elapsed);
        }
        let wait = quit.map_or(Duration::ZERO, |q| q.wait);
        // re-verified on every send: the escalation can come seconds after the decision
        let due = match e.signalled {
            None => match &e.asked {
                Asked::Typed(at) if elapsed < *at + wait => None,
                _ => Some(signal),
            },
            Some(at) if !e.escalated => escalate.filter(|(after, _)| elapsed >= at + *after).map(|(_, s)| s),
            Some(_) => None,
        };
        let gone = match due.map(|sig| self.env.signal(target, sig)) {
            Some(Err(SignalError::Gone)) => {
                let msg = format!("pid {} is already gone", target.pid);
                host.log(LogLevel::Info, &format!("{}.already_gone", self.op.name), &msg);
                true
            }
            Some(Err(err)) => {
                let err = format!("pid {}: {err}", target.pid);
                self.finish(host, OpOutcome::Failed { step: self.at, label, err });
                return true;
            }
            Some(Ok(())) => {
                if e.signalled.is_none() {
                    e.signalled = Some(elapsed);
                } else {
                    e.escalated = true;
                }
                !self.env.pid_alive(target)
            }
            None => !self.env.pid_alive(target),
        };
        if !gone {
            return false;
        }
        if let Some(e) = self.ending.as_mut() {
            e.gone_at = Some(elapsed);
        }
        self.when_status_known(host, signal, escalate, elapsed)
    }

    /// Say how the program ended once its exit status is in, or the
    /// grace for it is out; `true` then.
    fn when_status_known(&mut self, host: &dyn PaneSessionHost, signal: i32, escalate: Option<(Duration, i32)>, elapsed: Duration) -> bool {
        let Some(e) = self.ending.as_mut() else { return true };
        let at = e.gone_at.unwrap_or(elapsed);
        let known = e.watch.as_mut().is_none_or(|w| w.status().is_some());
        if !known && elapsed < at + STATUS_GRACE {
            return false;
        }
        self.ended(host, signal, escalate, at);
        true
    }

    /// Type the quit keys if the program holds the shell's terminal,
    /// reads them as keys and is not busy; say what was done.
    fn ask_to_quit(&self, host: &dyn PaneSessionHost, target: ProcId, q: &QuitFirst, elapsed: Duration) -> Asked {
        match self.env.front(q.shell) {
            front::Front::Program { pid, .. } if pid == target.pid && self.env.pid_alive(target) => {}
            other => return Asked::NotInFront(format!("{other:?}").replace(' ', "_")),
        }
        let sid = host.shelld_session_id();
        let flags = front::local_flags(q.shell);
        let skip = if q.busy.is_some_and(|busy| busy(sid, target)) {
            Some("busy")
        } else {
            match flags {
                None => Some("tty_unknown"),
                Some(f) if f & libc::ISIG != 0 => Some("isig"),
                Some(_) => None,
            }
        };
        if let Some(why) = skip {
            let lflag = flags.map_or_else(|| "unknown".into(), |f| format!("{f:#x}"));
            let msg = format!("pane {sid} pid {} keys=skipped reason={why} lflag={lflag}", target.pid);
            host.log(LogLevel::Info, &format!("{}.quit_skipped", self.op.name), &msg);
            return Asked::Skipped(why);
        }
        // the flags are read here and the keys meet the line discipline
        // only after the trip through the session process; a program that
        // turns ISIG back on in between (codex starting to exit) gets them
        // as a SIGINT.  Nothing on this side can close that window, and
        // the signal path still follows if the program outlives it
        match self.type_into(host, Typed::Bytes(&q.keys)) {
            Ok(()) => Asked::Typed(elapsed),
            Err(why) => Asked::NotInFront(why.replace(' ', "_")),
        }
    }

    /// The program is gone: say how, and drop what it left switched on.
    fn ended(&mut self, host: &dyn PaneSessionHost, signal: i32, escalate: Option<(Duration, i32)>, elapsed: Duration) {
        let sid = host.shelld_session_id();
        let Some(e) = self.ending.as_mut() else { return };
        let sent = match (e.signalled, e.escalated) {
            (Some(_), true) => Some(signal_word(escalate.map_or(signal, |(_, s)| s))),
            (Some(_), false) => Some(signal_word(signal)),
            (None, _) => None,
        };
        let keys = match &e.asked {
            Asked::Typed(_) => "keys=sent".to_string(),
            Asked::Skipped(why) => format!("keys=skipped reason={why}"),
            Asked::NotInFront(why) => format!("keys=not_typed reason={why}"),
            Asked::NoKeys => "keys=none".to_string(),
        };
        let path = match (&e.asked, sent) {
            (_, Some(sig)) => format!("signal {keys} signal={sig}"),
            (Asked::Typed(_), None) => format!("quit {keys}"),
            (_, None) => format!("gone {keys}"),
        };
        let status = exit_watch::describe(e.watch.as_mut().and_then(ExitWatch::status));
        let line = format!("pane {sid} path={path} exit={status} after_ms={}", elapsed.as_millis());
        e.watch = None;
        host.log(LogLevel::Info, &format!("{}.ended", self.op.name), &line);
        // We took it down, so we own what it left switched on.  Mouse
        // reporting is the one mode that outlives its program here: a
        // signal produces no bytes, so the `CSI ? 1002 l` a clean exit
        // would have sent never happens, and whatever the pane falls
        // back to — usually a shell prompt — inherits a terminal that
        // encodes each scroll as `CSI < 64;x;y M` and types it in
        // (2026-09-01).
        let _ = self.env.io().reset_mouse_reporting(sid);
    }
}
