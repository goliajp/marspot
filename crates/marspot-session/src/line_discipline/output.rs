//! What output is put right while flags are owed.

use std::os::fd::RawFd;

use super::{LineGuard, exits, termios};

impl LineGuard {
    /// Whether output read now may have been written without the output
    /// processing that is owed, and is to get it here: flags are owed,
    /// and no program that chose raw mode has the terminal.
    pub fn output_is_raw(&self, master: RawFd, shell_pgrp: libc::pid_t) -> bool {
        if self.owed.is_none_or(|owed| owed.output == 0) {
            return false;
        }
        // SAFETY: tcgetpgrp on the pty master this session owns.
        let front = || unsafe { libc::tcgetpgrp(master) };
        let job = front();
        if job <= 0 || job == shell_pgrp {
            return true;
        }
        let canon = termios(master).is_none_or(|t| t.c_lflag & libc::ICANON != 0);
        // a group with nobody left in it chooses nothing: what it wrote
        // is put right whatever the terminal was in when it wrote it
        !chose_raw(job, canon, exits::not_execed(job), front()) || exits::ended(job)
    }
}

/// Whether the job seen in front has the terminal in a raw mode of its
/// own choosing: not canonical, past its exec, and still in front once
/// the settings had been read.
///
/// Who is in front and what the settings are take two calls.  A command
/// that ended between them left its name on the first and the shell's
/// line editor -- never canonical -- on the second, which read as a
/// program that had asked for raw mode: its output, written under the
/// damaged settings, was passed on without its carriage returns.
pub(super) fn chose_raw(job: libc::pid_t, canon: bool, unstarted: bool, front_after: libc::pid_t) -> bool {
    !canon && !unstarted && front_after == job
}

/// `bytes` as the terminal's output processing would have passed them
/// on: a carriage return before each line feed that has none.
pub fn with_carriage_returns(bytes: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 8);
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' && (i == 0 || bytes[i - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}
