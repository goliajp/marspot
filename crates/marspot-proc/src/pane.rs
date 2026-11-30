//! The kernel's view of one pane: who owns its tty and what else its
//! shell is holding.

use crate::{NODEV, ProcRow, child_pids, proc_row};


/// The kernel's view of a pane, from the tty's foreground process
/// group and the shell's own children.  Total: every pane maps to
/// exactly one variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Generic {
    /// The shell owns the tty and has no jobs at all.  Nothing of the
    /// user's is alive in this pane.
    Idle,
    /// The shell owns the tty, but jobs exist off the foreground —
    /// suspended (`^Z`) or backgrounded (`cmd &`).
    ///
    /// This variant is the reason the machine exists: the old model
    /// reported this pane as "at a prompt", i.e. indistinguishable
    /// from `Idle`, so a pane with a suspended claude in it looked
    /// safe to reclaim.
    PromptWithJobs { stopped: u16, running: u16 },
    /// A job owns the tty.
    Foreground { pgid: i32, leader: Option<JobLeader> },
    /// No information: the shell pid is gone, has no controlling
    /// terminal, or the tty reports no foreground group.
    Unknown,
}

impl Generic {
    pub fn label(&self) -> &'static str {
        match self {
            Generic::Idle => "idle",
            Generic::PromptWithJobs { .. } => "prompt_with_jobs",
            Generic::Foreground { .. } => "foreground",
            Generic::Unknown => "unknown",
        }
    }
}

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
pub fn observe_pane(shell_pid: i32) -> Generic {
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
pub fn classify_pane(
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

/// The process at the head of a foreground job — what the user
/// launched (`claude`, `vim`, `cargo`, `ssh`), not whatever it has
/// since forked underneath.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobLeader {
    pub pid: i32,
    /// `pbi_comm`, i.e. the first 16 bytes of the **executable file's**
    /// name.  A coarse label, NOT the program identity: probed against
    /// the 10 live claude panes on this host, every one reports
    /// `2.1.220` (claude execs a version-named file), not `claude`.  A
    /// caller that needs to know *which program* this is must read
    /// `proc_cmdline(pid)` — which is what the claudecode plugin's own
    /// `looks_like_claudecode` already does.
    pub comm: String,
    /// Start time, unix seconds.  Against the observation time this
    /// gives "how long has this job held the pane" with no history
    /// kept anywhere.
    pub start_unix: u64,
}
