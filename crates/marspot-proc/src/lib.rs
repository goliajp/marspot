//! marspot-proc: read-only facts about the processes on this machine.
//!
//! macOS process inspection — minimal FFI glue for "list every pid",
//! "what's this pid's cwd / cmdline / parent".  Used by the
//! claudecode plugin to walk down from a shelld session's child_pid
//! (the zsh at the top of the PTY) into the descendant `node` /
//! `claude` process and pull its working directory.
//!
//! Why hand-roll vs. crate: per the project's self-build principle,
//! this is one BSD sysctl + one proc_pidinfo + one KERN_PROCARGS2 —
//! ~150 lines over hand-written bindings, not worth pulling in a deps
//! tree.
//!
//! All public functions are best-effort: on error we return None or
//! an empty vec.  Plugin tick is on the host-budget-policed path —
//! must not panic.

use std::ffi::CStr;
use std::path::PathBuf;

mod args;
mod front_claude;
mod ident;
mod pane_cwd;
mod probes;
mod program;
mod stat;
mod table;

pub use args::{proc_argv, proc_cmdline, proc_env_value, proc_env_values, release_room};
pub use front_claude::claude_in_front;
pub use ident::{ProcId, SignalError, proc_id, proc_image, signal};
pub use pane_cwd::{pane_cwd, pane_cwd_under};
pub use probes::{Zombie, cpu_with_children, exe_path, fd_path, proc_cpu_time_ns, zombies};
pub use program::{program_name, program_name_of_path};
pub use stat::{ProcStat, proc_stat};
pub use table::{ProcNode, ProcTable, descendants_of, flatten_pre_order, tree_rooted_at};

/// One process as returned by the sysctl table.  We only keep what
/// the plugin actually needs.
#[derive(Clone, Debug)]
pub struct ProcRow {
    pub pid: i32,
    pub ppid: i32,
    /// `kp_proc.p_comm` — first 16 bytes of the executable name, NUL-
    /// trimmed.  Cheap; enough for "is this `node`?".
    pub comm: String,
    /// Wall-clock start time, unix seconds (`pbi_start_tvsec`).  Comes
    /// free with the `proc_bsdinfo` this table already fetches per pid.
    /// The claudecode plugin compares it against a session file's mtime
    /// to tell "this process is writing that session" from "that file
    /// belongs to something older than this process".
    pub start_unix: u64,
    /// Start time in microseconds (`pbi_start_tvsec`, `pbi_start_tvusec`):
    /// with the pid, the identity of this process.
    pub start_us: u64,
    /// `pbi_pgid` — this process's own process-group id.  A job's
    /// top-level process is the group leader, i.e. `pgid == pid`.
    pub pgid: i32,
    /// `e_tdev` — device number of the controlling terminal, [`NODEV`]
    /// when the process has none.  Every process in one pane's PTY shares this,
    /// so it identifies "which pane is this".
    pub tty_dev: u32,
    /// `e_tpgid` — the **foreground** process group of this process's
    /// controlling terminal, i.e. what `tcgetpgrp()` on that tty would
    /// return.  The kernel reports the same value on every process
    /// sharing the tty, so one row answers "who currently owns the
    /// pane's keyboard" without opening the device.  0 / negative when
    /// there is no tty or no foreground group.
    pub tty_fg_pgid: i32,
    /// `pbi_status` — `SRUN` / `SSLEEP` / `SSTOP` / `SZOMB`.  Comes off
    /// the same struct as everything above.  `SSTOP` is what tells a
    /// `^Z`-suspended job apart from one that simply is not in the
    /// foreground, and that distinction is the difference between "this
    /// pane is empty" and "this pane has the user's work parked in it".
    pub status: u32,
    /// `PROC_FLAG_EXEC`: the process has exec'd since its fork.  Until
    /// then it carries its parent's argv, whatever its `comm` becomes.
    pub execed: bool,
}

impl ProcRow {
    pub fn id(&self) -> ProcId {
        ProcId { pid: self.pid, start_us: self.start_us }
    }

    /// Suspended (`^Z`, `SIGSTOP`).  Not "not running" — a stopped
    /// process holds all of its state and resumes on `fg`.
    pub fn is_stopped(&self) -> bool {
        self.status == marspot_sys::SSTOP
    }

    /// Exited but not yet reaped.  Counts as neither running nor
    /// stopped; a zombie in a pane is not work in progress.
    pub fn is_zombie(&self) -> bool {
        self.status == marspot_sys::SZOMB
    }
}

/// Snapshot of every running process on the host (kernel-level scan
/// via `sysctl(KERN_PROC, KERN_PROC_ALL)`).  Equivalent to walking
/// `ps -A` without spawning a process.  Typically 300–600 rows on
/// a dev machine; the table is materialised into a Vec we own.
pub fn list_all_procs() -> Vec<ProcRow> {
    WALKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    list_all_procs_inner().unwrap_or_default()
}

static WALKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times this process has walked the whole process table.
pub fn table_walks() -> u64 {
    WALKS.load(std::sync::atomic::Ordering::Relaxed)
}

fn list_all_procs_inner() -> Option<Vec<ProcRow>> {
    // <sys/proc_info.h>
    const PROC_ALL_PIDS: u32 = 1;
    const PID: usize = std::mem::size_of::<marspot_sys::pid_t>();
    const ATTEMPTS: usize = 6;
    let sized = unsafe { marspot_sys::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if sized <= 0 {
        return None;
    }
    // slack for processes forked between the sizing call and the fill
    let mut slots = sized as usize / PID + 256;
    let mut pids: Vec<marspot_sys::pid_t> = Vec::new();
    for attempt in 0..ATTEMPTS {
        pids.clear();
        pids.resize(slots, 0);
        let got = unsafe {
            marspot_sys::proc_listpids(
                PROC_ALL_PIDS,
                0,
                pids.as_mut_ptr() as *mut marspot_sys::c_void,
                (slots * PID) as i32,
            )
        };
        if got <= 0 {
            return None;
        }
        let count = (got as usize / PID).min(slots);
        // a full buffer may have cut processes off the end
        if count < slots || attempt + 1 == ATTEMPTS {
            pids.truncate(count);
            break;
        }
        slots *= 2;
    }
    let mut out = Vec::with_capacity(pids.len());
    for pid in pids {
        if pid <= 0 {
            continue;
        }
        // None = exited between listpids and pidinfo
        if let Some(row) = proc_row(pid) {
            out.push(row);
        }
    }
    Some(out)
}

/// The kernel's `e_tdev` for a process with no controlling terminal:
/// `NODEV`, `(dev_t)-1` in `<sys/param.h>`, as the unsigned field holds it.
pub const NODEV: u32 = u32::MAX;

/// One process's row, without the table walk — a single
/// `proc_pidinfo(PROC_PIDTBSDINFO)`.  None when the pid is gone or the
/// call is refused.
pub fn proc_row(pid: i32) -> Option<ProcRow> {
    // <sys/proc_info.h>
    const PROC_FLAG_EXEC: u32 = 0x4000;
    let info = ident::bsdinfo(pid).ok()?;
    let comm = unsafe { CStr::from_ptr(info.pbi_comm.as_ptr()) }.to_string_lossy().into_owned();
    Some(ProcRow {
        pid,
        ppid: info.pbi_ppid as i32,
        comm,
        start_unix: info.pbi_start_tvsec,
        start_us: ident::start_us_of(&info),
        pgid: info.pbi_pgid as i32,
        tty_dev: info.e_tdev,
        tty_fg_pgid: info.e_tpgid as i32,
        status: info.pbi_status,
        execed: info.pbi_flags & PROC_FLAG_EXEC != 0,
    })
}

/// CPU time of `root` plus every descendant, nanoseconds.  Processes
/// that vanish mid-walk are skipped rather than failing the sum: this
/// feeds a "has anything moved since last time" comparison, and a
/// disappearing child is itself not work in flight.
pub fn subtree_cpu_time_ns(root: i32, procs: &[ProcRow]) -> u64 {
    let mut total = proc_cpu_time_ns(root).unwrap_or(0);
    for d in descendants_of(root, procs) {
        total = total.saturating_add(proc_cpu_time_ns(d.pid).unwrap_or(0));
    }
    total
}

/// Direct children of `pid`, via `proc_listchildpids` — one syscall,
/// no table walk.  Empty on error or when there are none.
///
/// The shell's direct children ARE its jobs: job control puts each one
/// in its own process group under the shell, whether it ends up in the
/// foreground, the background, or suspended.
pub fn child_pids(pid: i32) -> Vec<i32> {
    // Two things about this call are not what `proc_listpids` teaches,
    // and both were measured rather than assumed after the first
    // version of this function silently returned nothing:
    //
    //   1. The return value is the number of **entries** written, not
    //      a byte count.  One child returns 1.  Dividing it by
    //      `size_of::<pid_t>()` — the pattern the sibling API needs —
    //      yields 0, i.e. "this process has no children", for every
    //      process with fewer than four of them.
    //   2. The NULL-buffer sizing call does not size *these* results:
    //      asked about a process with exactly one child it answered
    //      971.  So there is nothing to size against; pass a buffer
    //      and grow it while it comes back full.
    const START: usize = 64;
    const MAX: usize = 4096;
    let mut cap = START;
    loop {
        let mut buf: Vec<marspot_sys::pid_t> = vec![0; cap];
        let n = unsafe {
            marspot_sys::proc_listchildpids(
                pid,
                buf.as_mut_ptr() as *mut marspot_sys::c_void,
                (buf.len() * std::mem::size_of::<marspot_sys::pid_t>()) as i32,
            )
        };
        if n <= 0 {
            return Vec::new();
        }
        let n = n as usize;
        if n < cap || cap >= MAX {
            buf.truncate(n.min(cap));
            return buf.into_iter().filter(|p| *p > 0).collect();
        }
        cap *= 4;
    }
}

/// Working directory of `pid` via `proc_pidinfo(PROC_PIDVNODEPATHINFO)`.
/// Returns None when the process has exited, when SIP / sandbox blocks
/// the call, or when the cwd isn't a regular path.
pub fn proc_cwd(pid: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info: marspot_sys::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let r = unsafe {
        marspot_sys::proc_pidinfo(
            pid,
            marspot_sys::PROC_PIDVNODEPATHINFO,
            0,
            &mut info as *mut _ as *mut marspot_sys::c_void,
            std::mem::size_of::<marspot_sys::proc_vnodepathinfo>() as i32,
        )
    };
    if r <= 0 {
        return None;
    }
    // pvi_cdir.vip_path is NUL-terminated.  The binding declares it as
    // a 2-D array (32×32 = 1024 bytes), so cast through
    // a raw byte pointer rather than `.as_ptr()` (which inherits the
    // inner array element type and fails the CStr signature).
    let path_buf = &info.pvi_cdir.vip_path;
    let cstr = unsafe { CStr::from_ptr(path_buf.as_ptr() as *const marspot_sys::c_char) };
    let bytes = cstr.to_bytes();
    if bytes.is_empty() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}


/// F3+1 — send `signal` to `pid`.  Thin wrapper over `kill(2)`
/// so callers can `?` it without sprinkling `unsafe` everywhere.
/// Use `marspot_sys::SIGTERM` for graceful, `marspot_sys::SIGKILL` for force.
/// `pid > 0` only — passing 0 / -1 / a pgid is intentionally not
/// allowed here (the UI panel only ever has individual pids; the
/// "negative pgid = whole group" trick is a foot-gun in the
/// general case).
pub fn kill_pid(pid: i32, signal: i32) -> std::io::Result<()> {
    if pid <= 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to kill pid {pid} (must be > 1)"),
        ));
    }
    let r = unsafe { marspot_sys::kill(pid, signal) };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// F3+1 — check whether `pid` is still alive.  Uses `kill(pid, 0)` —
/// the kernel performs the existence + permission check without
/// delivering a signal.  Returns false on ESRCH (gone) or EPERM
/// (alive but not ours).
pub fn pid_is_alive(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    let r = unsafe { marspot_sys::kill(pid, 0) };
    if r == 0 {
        return true;
    }
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    errno == marspot_sys::EPERM
}

#[cfg(test)]
mod tests;
