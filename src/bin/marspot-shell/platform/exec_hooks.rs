//! The one way this binary replaces its own image, and what has to end
//! before it does.
//!
//! Whatever owns something an exec would leave behind (a relay waiting
//! on a pipe, a kill still queued) registers a hook here at start-up:
//! `before` runs right before the exec, `failed` when it returned.  An
//! owner whose state outlives the image sets it on the command in
//! `carry`.  The table knows hooks by name only, so the exec sites name
//! no owner.

use std::sync::Mutex;

use marspot_term::exec_contract::{self, ExecKind};

/// Hooks a binary may register; a handful exist.
const CAP: usize = 8;

#[derive(Clone, Copy)]
pub(crate) struct ExecHook {
    pub(crate) name: &'static str,
    pub(crate) before: fn(),
    pub(crate) failed: Option<fn()>,
    /// Sets on the command the variables the owner hands the next
    /// image; each must be listed for the kind of exec.
    pub(crate) carry: Option<fn(&mut std::process::Command)>,
}

static HOOKS: Mutex<Vec<ExecHook>> = Mutex::new(Vec::new());

/// Add `hook`, or replace the one of the same name in its place: the
/// hooks run in the order they were first registered.
pub(crate) fn register(hook: ExecHook) {
    let mut hooks = HOOKS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(h) = hooks.iter_mut().find(|h| h.name == hook.name) {
        *h = hook;
        return;
    }
    assert!(hooks.len() < CAP, "exec hook table full at {}", hook.name);
    hooks.push(hook);
}

/// The registered hooks' names, in the order they run.
#[cfg(test)]
pub(crate) fn names() -> Vec<&'static str> {
    snapshot().iter().map(|h| h.name).collect()
}

fn snapshot() -> Vec<ExecHook> {
    HOOKS.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Exec `cmd` as this process's next image, after every hook's
/// `before`, carrying what an exec of `kind` carries and nothing else.
/// Returns only when the exec failed, after every hook's `failed`.
pub(crate) fn exec_prepared(kind: ExecKind, cmd: &mut std::process::Command) -> std::io::Error {
    // copied out: a hook may register, and the lock is not held across the exec
    let hooks = snapshot();
    for c in hooks.iter().filter_map(|h| h.carry) {
        c(cmd);
    }
    for h in &hooks {
        (h.before)();
    }
    // the sweep and the exec under the exec lock: no descriptor another
    // thread makes in two steps is caught between them
    let err = marspot_term::exec_lock::replacing(|| {
        exec_contract::prepare_command_exec(kind, cmd, &[]);
        std::os::unix::process::CommandExt::exec(cmd)
    });
    for f in hooks.iter().filter_map(|h| h.failed) {
        f();
    }
    err
}

#[cfg(test)]
#[path = "exec_hooks_tests.rs"]
mod tests;
