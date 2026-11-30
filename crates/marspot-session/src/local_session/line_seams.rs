//! What the `line_discipline` tests read off a pane, and how they hold
//! its line guard up.

use super::LocalSession;

impl LocalSession {
    /// Repairs started so far, and whether one is pending.
    pub(crate) fn line_repairs(&self) -> (u64, bool) {
        (self.line.repairs(), self.line.pending())
    }

    /// The pty's master side and the shell's pid.
    pub(crate) fn tty(&self) -> (std::os::fd::RawFd, libc::pid_t) {
        (self.pty.raw_master(), self.shell_pgrp())
    }

    /// What a fresh image knows of the line after a swap, before
    /// the manifest is read: nothing.
    pub(crate) fn forget_line(&mut self) {
        self.line = Default::default();
    }

    /// Hold Enter up, before the line guard looks, until `until` says
    /// the command got far enough.
    pub(crate) fn enter_stalls(&mut self, until: Option<Box<dyn FnMut() -> bool + Send>>) {
        self.line.stall_enter_until(until);
    }

    /// Look at nothing until lifted, output still read; lifting it
    /// makes up the looks put off meanwhile.
    pub(crate) fn blind(&mut self, on: bool) {
        self.line.set_blind(on);
    }

    /// A look the line guard put off is still owed.
    pub(crate) fn line_look_owed(&self) -> bool {
        self.line.look_owed()
    }

    /// Everything written has reached the pty.
    pub(crate) fn input_delivered(&self) -> bool {
        self.writer.backlog() == 0
    }

    /// The tty's input, output and local flags.
    pub(crate) fn pty_flags(&self) -> (libc::tcflag_t, libc::tcflag_t, libc::tcflag_t) {
        // SAFETY: an all-zero termios is a valid value for tcgetattr to
        // fill, from the master of the pty this session owns.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        unsafe { libc::tcgetattr(self.pty.raw_master(), &mut t) };
        (t.c_iflag, t.c_oflag, t.c_lflag)
    }
}
