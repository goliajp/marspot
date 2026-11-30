//! The kernel half of a pane's state: the process table's view of one
//! pane, in the pane state machine's alphabet.

use marspot_agent::state::{Generic, JobLeader};
use marspot_proc::{NODEV, ProcRow, child_pids, proc_row};

/// The kernel half of a pane's state: who owns the tty, and what else
/// the shell is holding.
///
/// Cost is 2 syscalls for a quiet pane (the shell's row + its child
/// list) plus one per job, which at the shell's 1 s sweep is the same
/// order as the cwd sweep that already runs.
///
/// This replaces `pane_foreground`, which could not tell an empty pane
/// from one with a suspended job in it — both looked like "at a
/// prompt".
pub(crate) fn observe_pane(shell_pid: i32) -> Generic {
    let Some(shell) = proc_row(shell_pid) else {
        return Generic::Unknown;
    };
    // Only the foreground branch needs the leader, and only the
    // shell-in-front branch needs the children — fetch each lazily so
    // a busy pane costs 2 syscalls and a quiet one costs 2 + jobs.
    let fg_leader = (shell.tty_fg_pgid > 0 && shell.tty_fg_pgid != shell.pgid)
        .then(|| proc_row(shell.tty_fg_pgid))
        .flatten();
    let children: Vec<ProcRow> = if shell.tty_fg_pgid == shell.pgid {
        child_pids(shell_pid).into_iter().filter_map(proc_row).collect()
    } else {
        Vec::new()
    };
    classify_pane(&shell, fg_leader.as_ref(), &children)
}

/// The classification rules, as a pure function of rows already read —
/// so every branch is testable without arranging real jobs on a real
/// tty (which is exactly what "a pane with a suspended job" is
/// awkward to arrange in a unit test).
pub(crate) fn classify_pane(
    shell: &ProcRow,
    fg_leader: Option<&ProcRow>,
    children: &[ProcRow],
) -> Generic {
    if shell.tty_dev == NODEV || shell.tty_fg_pgid <= 0 {
        return Generic::Unknown;
    }
    if shell.tty_fg_pgid != shell.pgid {
        // A job owns the tty.  Believe a leader only if it shares the
        // pane's terminal: pids are recycled, and a stale pgid could
        // name an unrelated process on another tty.
        let leader = fg_leader
            .filter(|p| p.tty_dev == shell.tty_dev && p.pid == shell.tty_fg_pgid)
            .map(|p| JobLeader {
                pid: p.pid,
                comm: p.comm.clone(),
                start_unix: p.start_unix,
            });
        return Generic::Foreground { pgid: shell.tty_fg_pgid, leader };
    }
    // The shell owns the tty.  Whether the pane is actually empty
    // depends on what it is still holding: `^Z`-suspended jobs and
    // `cmd &` background jobs both live on with the shell in front,
    // and the old model could see neither.
    let (mut stopped, mut running) = (0u16, 0u16);
    for row in children {
        if row.is_zombie() {
            continue; // exited, just not reaped — not work in progress
        }
        if row.pgid == shell.pgid {
            continue; // in the shell's own group, so not a job
        }
        if row.is_stopped() {
            stopped = stopped.saturating_add(1);
        } else {
            running = running.saturating_add(1);
        }
    }
    if stopped == 0 && running == 0 {
        Generic::Idle
    } else {
        Generic::PromptWithJobs { stopped, running }
    }
}

#[cfg(test)]
#[path = "kernel_tests.rs"]
mod tests;
