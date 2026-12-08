//! Putting the tty back after a program died holding it in raw mode.
//!
//! A full-screen program clears `OPOST`, `ISIG`, `ICRNL` and the rest,
//! and puts them back on its way out. Killed by a signal it never gets
//! to, and zsh takes whatever the terminal holds when its job ends as
//! the settings for every command after it (`gettyinfo(&shttyinfo)` in
//! `update_job`, whatever the exit status): `ls` then staircases across
//! the pane and Ctrl-C does nothing until someone types `stty sane`.
//! bash restores its own copy when a job dies by a signal; zsh only
//! puts `ICANON` and `ECHO` back.
//!
//! The session sees the tty from the master side, when it looks: on
//! output, and every millisecond for a moment after Enter. It keeps the
//! flags the terminal had while the shell was last in front, across
//! updates too (`carry`), and learns how each foreground job ended from
//! kqueue (`NOTE_EXITSTATUS`, for the job's group leader). When the
//! shell is back in front with flags missing:
//!
//! - the leader exited 0: the change was asked for (`stty -opost`), and
//!   is left alone;
//! - the leader died by a signal: the output, signal and newline flags
//!   the terminal had before are owed back;
//! - the leader exited non-zero: only `OPOST` and `ONLCR` are;
//! - its ending could not be read: nothing is done. That is a program
//!   so short it was gone before it could be watched (`stty` itself,
//!   often), a stopped job, or one this user may not signal.
//!
//! `ICANON` and `ECHO` are never touched: a shell with a line editor
//! runs with them off at its prompt and on for its commands, and looks
//! after both itself.
//!
//! Setting the flags once is not enough, because the shell has already
//! copied the damaged settings and applies them again each time it
//! leaves its line editor. So what is owed is put back whenever the
//! shell is in front, and once more when the shell hands the terminal
//! to its next command -- recognisable because the shell's copy has
//! `ICANON` on, which a raw-mode program's never has. If that command
//! was still running once the flags were in place, the shell copies
//! them when it ends and the repair is over -- unless it ends with the
//! flags it was handed missing gone again: it saved the settings before
//! they were put back, wrote those back on its way out, and the shell
//! copied that. Put back to a command that had already exited, they
//! came after the shell's copy was taken. A job that is already in raw
//! mode when first seen is never touched.
//!
//! A command can come and go between two looks, so the repair cannot
//! wait to see a job. What the shell's copy holds shows on the terminal
//! twice per line entered: when the shell applies it for the command,
//! and when its line editor starts again from it (zsh's editor leaves
//! `OPOST` and `ISIG` as the copy has them). Flags missing there mean
//! the copy is still damaged -- an empty line or a builtin changes
//! nothing -- and the repair goes on; nothing missing means it is done.
//! However many commands leave the copy damaged, the repair goes on:
//! stopping there leaves the shell writing it back after every job. A
//! line that shows neither -- the shell has not got to it yet, or it
//! keeps no copy -- concludes nothing by itself, however long that
//! lasts; such lines are counted when the next one is entered, and a
//! few in a row with nothing seen missing between them end the repair.
//!
//! Nothing above decides what the first command's output looks like:
//! the session cannot be told when the shell writes the settings, only
//! look, and a command can print before any look. So while output
//! flags are owed, output is put right as it is read instead: a line
//! feed gets its carriage return unless a program that chose raw mode
//! has the terminal (`output_is_raw`). Doing that to output the
//! terminal had already processed changes nothing.
//!
//! bash keeps no copy across commands: readline saves what the terminal
//! holds when its prompt starts -- before any repair of that prompt --
//! and puts that back on Enter, raw mode and all, for the command. Its
//! flags go back while the shell is still in front, or while the
//! command's process has not called exec and cannot have asked for
//! anything. A command first seen in raw mode after its exec
//! may have asked for it and is left alone, output included, for as
//! long as anything of it is running: once every process of the
//! foreground group has exited, what it printed is put right, since a
//! program that is gone chose nothing. The terminal is not written to
//! then -- the shell is about to, and a write across the shell's own
//! undoes it -- so only the output is.
//!
//! What is left is a limit, not a verdict that can be wrong: under bash,
//! a command that is still running when its output is read, and was
//! never seen before its exec, staircases until it ends. Who wrote the
//! raw settings it runs under cannot be told from the terminal by then:
//! the shell handing them over and a program setting them again leave
//! the same state. It takes the session not running between Enter and
//! the command's exec: bash 3.2 execs about 4 ms after Enter (3.3 to
//! 6.4 ms over 400 commands on an M4 Pro at a load of 11 to 18), and a
//! thread that does nothing but look was kept from looking for at most
//! 0.5 ms there, and for up to 21 ms at a load of 105.

use std::os::fd::RawFd;
use std::time::{Duration, Instant};

pub use carry::Carried;
pub use output::with_carriage_returns;
use exits::Ending;
use flags::{ALL, Flags, OUTPUT};

mod carry;
mod exits;
mod flags;
mod output;

/// How long the loop looks every millisecond after Enter, and after the
/// shell read the line. zsh applies its copy of the settings about 0.4 ms
/// after reading the line and the command it starts needs a few more to
/// print (measured).
const HOT_FOR: Duration = Duration::from_millis(30);
const HOT_POLL: Duration = Duration::from_millis(1);
/// How long Enter watches for the shell's hand-over before going back
/// to the loop. Only the shell's copy heals sooner for it; what the
/// command prints is right either way.
const ENTER_WATCH: Duration = Duration::from_millis(3);
/// How long after Enter the loop keeps looking every millisecond for a
/// line whose outcome has not shown. Past it the repair stays pending
/// and is taken up again by the next output.
const WAIT_POLL_FOR: Duration = Duration::from_secs(2);
/// A repair is over after this many lines in a row that the shell read
/// with nothing owed seen missing: a shell that keeps no copy shows its
/// settings no other way.
const SETTLED_AFTER_LINES: u8 = 3;
/// The flags are re-read at most this often while the shell is in front.
const KEEP_EVERY: Duration = Duration::from_millis(100);
/// Outside the moment after Enter, the terminal is looked at no more
/// often than this however fast output arrives; a look that was put
/// off is made up on the loop's next wake.
const LOOK_EVERY: Duration = Duration::from_millis(1);

struct Job {
    leader: libc::pid_t,
    /// It had the terminal with everything owed in place while it was
    /// still running, so the shell copies good settings when it ends.
    healed: bool,
    /// What is owed that it was handed without. A program that saved its
    /// settings before they were put back writes those back on its way
    /// out, and the shell copies them.
    lacked: Flags,
}

/// How far the line entered at the prompt has been followed while a
/// repair is pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Entered {
    /// The shell has not been seen applying its copy yet; `read` once
    /// the line was seen gone from the terminal's input queue.
    Waiting { since: Instant, read: bool },
}

#[derive(Default)]
pub struct LineGuard {
    kept: Option<Flags>,
    kept_at: Option<Instant>,
    job: Option<Job>,
    /// Flags owed back to the terminal; a repair is pending while set.
    owed: Option<Flags>,
    /// Lines the shell read since anything owed was last seen missing.
    quiet: u8,
    entered: Option<Entered>,
    /// Input queued for the pty had not all reached it at the last look.
    undelivered: bool,
    hot_until: Option<Instant>,
    last_look: Option<Instant>,
    /// A look was put off by `LOOK_EVERY` and is still owed.
    look_owed: bool,
    exits: exits::Exits,
    repairs: u64,
    /// Enter is held up until this says the command got as far as the
    /// test needs: a machine too busy to run this thread meanwhile.
    #[cfg(test)]
    enter_stalls: Option<Box<dyn FnMut() -> bool + Send>>,
    /// Nothing is looked at while output is still read: a loop too busy
    /// to look, until the test lifts it.
    #[cfg(test)]
    blind: bool,
}

impl LineGuard {
    /// Input was queued for the pty. After Enter the loop looks often
    /// for a moment, so a job that never prints is still seen in front.
    ///
    /// While a repair is pending and the shell is in front, Enter is
    /// also when the shell applies its damaged copy again, so this
    /// watches for it briefly.
    pub fn wrote_input(&mut self, master: RawFd, shell_pgrp: libc::pid_t, bytes: &[u8]) {
        if !bytes.iter().any(|b| *b == b'\r' || *b == b'\n') {
            return;
        }
        #[cfg(test)]
        if let Some(until) = self.enter_stalls.as_mut() {
            let end = Instant::now() + Duration::from_secs(30);
            while !until() {
                assert!(Instant::now() < end, "what Enter was held up for never came");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let at = Instant::now();
        self.hot_until = Some(at + HOT_FOR);
        let (Some(owed), None) = (self.owed, &self.job) else { return };
        if matches!(self.entered, Some(Entered::Waiting { read: true, .. })) {
            // the last line was read and showed nothing of a copy
            self.quiet += 1;
            if self.quiet >= SETTLED_AFTER_LINES {
                self.end_repair();
                return;
            }
        }
        self.entered = Some(Entered::Waiting { since: at, read: false });
        #[cfg(test)]
        if self.blind {
            return;
        }
        self.watch_enter(master, shell_pgrp, owed, at);
    }

    /// For a moment after Enter: the job that came to the front, or the
    /// shell's copy of the settings applied again.
    fn watch_enter(&mut self, master: RawFd, shell_pgrp: libc::pid_t, owed: Flags, at: Instant) {
        while at.elapsed() < ENTER_WATCH {
            // SAFETY: tcgetpgrp on the pty master this session owns.
            let front = unsafe { libc::tcgetpgrp(master) };
            if front > 0 && front != shell_pgrp {
                self.saw(master, front, shell_pgrp, 0, Instant::now());
                return;
            }
            let Some(t) = termios(master) else { return };
            let canon = t.c_lflag & libc::ICANON != 0;
            let missing = !owed.missing_from(Flags::of(&t)).is_empty();
            if canon && !missing {
                self.end_repair();
                return;
            }
            if missing {
                self.quiet = 0;
            }
            if !canon && missing {
                // readline put back what it saved, or zsh's editor is
                // back already from a damaged copy
                put_back(master, shell_pgrp, owed, false);
                self.entered = None;
                return;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    /// How soon the session loop should look again.
    pub fn poll_every(&self) -> Option<Duration> {
        self.wants_look().then_some(HOT_POLL)
    }

    /// Whether to look even though no output arrived.
    pub fn wants_look(&self) -> bool {
        self.look_owed
            || self.hot_until.is_some_and(|t| Instant::now() < t)
            || matches!(self.entered, Some(Entered::Waiting { since, .. }) if since.elapsed() < WAIT_POLL_FOR)
    }

    pub fn look(&mut self, master: RawFd, shell_pgrp: libc::pid_t, session_id: u64, delivered: bool) {
        let at = Instant::now();
        self.undelivered = !delivered;
        #[cfg(test)]
        if self.blind {
            self.look_owed = true;
            return;
        }
        let hot = self.hot_until.is_some_and(|t| at < t);
        if !hot && self.last_look.is_some_and(|t| at.duration_since(t) < LOOK_EVERY) {
            self.look_owed = true;
            return;
        }
        self.look_owed = false;
        self.last_look = Some(at);
        // SAFETY: tcgetpgrp on the pty master this session owns.
        let front = unsafe { libc::tcgetpgrp(master) };
        if front <= 0 {
            // nothing to follow the line with, and `Waiting` keeps the loop awake
            self.entered = None;
            return;
        }
        self.saw(master, front, shell_pgrp, session_id, at);
    }

    /// `front` came to the front: watch its end, note the owed flags it lacked.
    fn job_started(&mut self, master: RawFd, front: libc::pid_t, shell_pgrp: libc::pid_t) {
        let watched = self.exits.watch(front);
        let lacked = self.owed.and_then(|o| termios(master).map(|t| o.missing_from(Flags::of(&t))));
        let lacked = lacked.unwrap_or_default();
        // the shell copies the settings once the job has ended:
        // what was put back after that it never saw
        let healed = self.owed.is_some_and(|owed| hand_over(master, shell_pgrp, front, owed))
            && watched
            && self.exits.ending_of(front) == Ending::Unknown;
        self.job = Some(Job { leader: front, healed, lacked });
        self.hot_until = None;
        // the job's end settles the line from here
        self.entered = None;
    }

    /// `job` ended with the terminal at `now`: the repair ends unless it put
    /// back what it lacked; one starts if it damaged the kept settings.
    fn job_ended(&mut self, job: Job, now: Flags, session_id: u64) {
        let ending = self.exits.ending_of(job.leader);
        let put_back_again = self.owed.is_some_and(|o| !o.and(job.lacked).missing_from(now).is_empty());
        if job.healed && !put_back_again {
            self.end_repair();
        }
        let (None, Some(kept)) = (self.owed, self.kept) else { return };
        let owed = match ending {
            Ending::Clean | Ending::Unknown => Flags::default(),
            Ending::Signalled => kept.and(ALL),
            Ending::Failed => kept.and(OUTPUT),
        };
        let lost = owed.missing_from(now);
        if lost.is_empty() {
            return;
        }
        self.owed = Some(owed);
        self.repairs += 1;
        marspot_term::lx_info!(
            "l3.tty_repair",
            "the foreground program ended without putting the terminal's \
             settings back; restoring them",
            session_id = session_id,
            ending = format!("{ending:?}"),
            oflag_lost = format!("{:#x}", lost.output),
            lflag_lost = format!("{:#x}", lost.local)
        );
    }

    /// `front` is the terminal's foreground group at `at`.
    fn saw(&mut self, master: RawFd, front: libc::pid_t, shell_pgrp: libc::pid_t, session_id: u64, at: Instant) {
        if front != shell_pgrp {
            if self.job.as_ref().is_none_or(|j| j.leader != front) {
                self.job_started(master, front, shell_pgrp);
            }
            return;
        }
        let job = self.job.take();
        let keep_due = self.kept_at.is_none_or(|kept| at.duration_since(kept) >= KEEP_EVERY);
        if job.is_none() && self.owed.is_none() && !keep_due {
            return;
        }
        let Some(t) = termios(master) else { return };
        let now = Flags::of(&t);
        if let Some(job) = job {
            self.job_ended(job, now, session_id);
        }
        let canon = t.c_lflag & libc::ICANON != 0;
        if let Some(owed) = self.owed {
            let missing = !owed.missing_from(now).is_empty();
            if missing {
                self.quiet = 0;
            }
            match self.entered {
                // after a line editor's prompt, `ICANON` on with nothing
                // missing is the shell's copy; a shell without an editor
                // keeps none, and what was put back has stayed
                Some(Entered::Waiting { .. }) if canon && !missing => self.end_repair(),
                // a prompt that has just started again shows the shell's copy
                Some(_) if !canon && missing => {
                    put_back(master, shell_pgrp, owed, false);
                    self.entered = None;
                }
                Some(Entered::Waiting { since, read: false })
                    if crate::reply_guard::queue_was_empty(master, !self.undelivered) =>
                {
                    self.entered = Some(Entered::Waiting { since, read: true });
                }
                _ if missing => {
                    put_back(master, shell_pgrp, owed, false);
                }
                _ => {}
            }
        }
        if self.owed.is_none() {
            self.kept = Some(now);
            self.kept_at = Some(at);
        }
    }

    fn end_repair(&mut self) {
        self.owed = None;
        self.quiet = 0;
        self.entered = None;
    }
}

/// A job has just been seen in front while flags are owed. True when it
/// has the terminal with all of them: either they were already there,
/// or the terminal is as the shell left it for a command and they are
/// put back now. That is `ICANON` on, or a leader that has not exec'd,
/// so raw mode is what the shell handed it (bash). Any other job in raw
/// mode is left alone.
fn hand_over(master: RawFd, shell_pgrp: libc::pid_t, front: libc::pid_t, owed: Flags) -> bool {
    if termios(master).is_some_and(|t| owed.missing_from(Flags::of(&t)).is_empty()) {
        return true;
    }
    let unstarted = exits::not_execed(front);
    put_back(master, shell_pgrp, owed, unstarted).is_some_and(|canon| canon || unstarted)
}

/// Puts `owed` back, and says whether the terminal was canonical when
/// it did.
///
/// Reading the settings and writing them back are two calls, and what
/// the shell writes between them is undone. For a builtin or an empty
/// line zsh writes twice within microseconds -- its copy for the
/// command, then its editor's settings -- and a write made across the
/// second left the editor reading a canonical, echoing terminal. So a
/// canonical terminal is only written to once a job has it, when the
/// shell waits and writes nothing; with the shell in front, only when
/// its editor's settings are on it.
///
/// Read and written through the slave side, opened before either so
/// that nothing slow comes between the two: set through the master, the
/// pty driver throws away the output still queued for it, and a prompt
/// the shell had just printed never arrived.
///
/// `unstarted`: the job in front has not exec'd, and its raw mode is the
/// shell's doing.
fn put_back(master: RawFd, shell_pgrp: libc::pid_t, owed: Flags, unstarted: bool) -> Option<bool> {
    let slave = crate::reply_guard::Slave::open(master)?;
    // SAFETY: tcgetpgrp on the pty master this session owns.
    let front = unsafe { libc::tcgetpgrp(master) };
    let mut t = termios(slave.fd())?;
    let canon = t.c_lflag & libc::ICANON != 0;
    let job = front > 0 && front != shell_pgrp;
    // a job in raw mode after its exec has settings of its own
    if owed.missing_from(Flags::of(&t)).is_empty() || job != canon && !(job && unstarted) {
        return None;
    }
    t.c_iflag |= owed.input;
    t.c_oflag |= owed.output;
    t.c_lflag |= owed.local;
    // SAFETY: tcsetattr on the slave of the pty this session owns, with
    // the settings just read from it.
    (unsafe { libc::tcsetattr(slave.fd(), libc::TCSANOW, &t) } == 0).then_some(canon)
}

/// The settings of the pty this session owns, read from either side.
fn termios(fd: RawFd) -> Option<libc::termios> {
    // SAFETY: an all-zero termios is a valid value for tcgetattr to fill.
    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr on a descriptor of that pty.
    (unsafe { libc::tcgetattr(fd, &mut t) } == 0).then_some(t)
}

#[cfg(test)]
mod tests {
    use crate::local_session::{LocalSession, test_pane_env};
    use failed_exit::shell_holding_the_raw_settings;
    use gate::Gate;
    use std::thread;
    use std::time::{Duration, Instant};

    /// Pump the way the session loop does: as often as the session asks.
    fn pump_until(s: &mut LocalSession, mut done: impl FnMut(&LocalSession) -> bool) -> bool {
        // a loaded runner starts a configured zsh slowly
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            s.pump();
            if done(s) {
                return true;
            }
            thread::sleep(s.reply_poll_every().unwrap_or(Duration::from_millis(5)));
        }
        false
    }

    fn pump_for(s: &mut LocalSession, d: Duration) {
        let end = Instant::now() + d;
        pump_until(s, |_| Instant::now() >= end);
    }

    /// Each row as it sits on screen, columns kept.
    fn rows(s: &LocalSession) -> Vec<String> {
        let g = s.terminal().grid();
        (0..g.rows())
            .map(|r| (0..g.cols()).map(|c| g.cell(c, r).ch).map(|c| if c == '\0' { ' ' } else { c }).collect())
            .collect()
    }

    fn screen(s: &LocalSession) -> String {
        rows(s).iter().map(|r| r.trim_end()).collect::<Vec<_>>().join("\n")
    }

    /// `first` on one row and `second` on the next, both from column 0:
    /// what two lines of output look like when newline still returns
    /// the carriage.
    fn stacked(s: &LocalSession, first: &str, second: &str) -> bool {
        rows(s).windows(2).any(|w| w[0].trim_end() == first && w[1].trim_end() == second)
    }

    /// The shell is in its line editor with nothing typed: the cursor
    /// sits after a bare prompt, and the terminal is out of canonical
    /// mode, which both shells' editors see to before they print one.
    fn at_prompt(s: &LocalSession) -> bool {
        let (col, row) = s.terminal().grid().cursor();
        let all = rows(s);
        let text = all[row as usize].trim_end();
        s.pty_in_raw_mode()
            && text.chars().count() >= 2
            && (text.ends_with('%') || text.ends_with('$'))
            && col as usize == text.chars().count() + 1
    }

    /// Type `line` and Enter at the prompt, and wait for the prompt
    /// after it.
    fn run(s: &mut LocalSession, line: &str) {
        // counted from the top of history, so a screen that scrolls
        // still shows the prompt coming back below the command
        let line_of = |s: &LocalSession| {
            let g = s.terminal().grid();
            g.scrollback_len() + g.cursor().1 as usize
        };
        let at = line_of(s);
        s.write(format!("{line}\r").as_bytes()).unwrap();
        assert!(
            pump_until(s, |s| line_of(s) > at && at_prompt(s)),
            "the prompt came back after {line:?}:\n{}",
            screen(s)
        );
    }

    fn shell_of(id: u64, rows: u16) -> LocalSession {
        let mut s = LocalSession::spawn(id, 100, rows, "", || {}).expect("spawn");
        assert!(pump_until(&mut s, at_prompt), "shell should come up:\n{}", screen(&s));
        s
    }

    fn shell(id: u64) -> LocalSession {
        shell_of(id, 30)
    }

    /// The pane's foreground job is one the session has seen as such.
    fn job_seen(s: &LocalSession) -> bool {
        let (master, shell) = s.tty();
        // SAFETY: tcgetpgrp on this test's own pty master.
        let front = unsafe { libc::tcgetpgrp(master) };
        front > 0 && front != shell && s.line_job_seen() == Some(front)
    }

    /// The shell has the terminal again and its prompt is up.
    fn shell_back(s: &LocalSession) -> bool {
        let (master, shell) = s.tty();
        // SAFETY: tcgetpgrp on this test's own pty master.
        let front = unsafe { libc::tcgetpgrp(master) };
        front == shell && at_prompt(s)
    }

    /// Kill the raw-mode program and wait for the shell to be back at
    /// its prompt -- and, when `repaired`, for the repair to have begun.
    fn kill_and_wait(s: &mut LocalSession, pid: libc::pid_t, signal: libc::c_int, repaired: bool) {
        // SAFETY: the pid the program in this test's own pane printed.
        unsafe { libc::kill(pid, signal) };
        assert!(
            pump_until(s, |s| at_prompt(s) && (!repaired || s.line_repairs().1)),
            "the shell is back at its prompt:\n{}",
            screen(s)
        );
    }

    /// Start a program that puts the terminal in raw mode and stays,
    /// as a full-screen program does. Returns its pid.
    fn raw_program(s: &mut LocalSession) -> libc::pid_t {
        s.write(b"sh -c 'stty raw -echo; printf \"UP%s.\" $$; exec sleep 30'\r").unwrap();
        let mut pid = 0;
        assert!(
            pump_until(s, |s| {
                let text = screen(s);
                let Some(at) = text.rfind("UP") else { return false };
                let digits: String = text[at + 2..].chars().take_while(char::is_ascii_digit).collect();
                if !text[at + 2 + digits.len()..].starts_with('.') {
                    return false;
                }
                pid = digits.parse().unwrap_or(0);
                pid > 0
            }),
            "the raw-mode program came up:\n{}",
            screen(s)
        );
        pid
    }

    /// `cmd` prints `first` and `second` on two rows; wait for the
    /// prompt after them. Returns whether they came out stacked.
    /// `look` is what the session does meanwhile, before it pumps on.
    fn prints_stacked(s: &mut LocalSession, cmd: &str, first: &str, second: &str, look: impl FnOnce(&mut LocalSession)) -> bool {
        s.write(format!("{cmd}\r").as_bytes()).unwrap();
        look(s);
        assert!(
            pump_until(s, |s| rows(s).iter().any(|r| r.trim() == second) && at_prompt(s)),
            "the command ran:\n{}",
            screen(s)
        );
        stacked(s, first, second)
    }

    /// Commands after the kill, as a person would type them, each
    /// printing as it should, until one the session saw holding the
    /// terminal has ended the repair. One that came and went between
    /// two looks leaves it pending, however many there are.
    ///
    /// Each says it is up and holds the terminal until the session has
    /// seen it, then prints: a bare `printf` is gone in a millisecond,
    /// and on a busy machine two hundred of them in a row went by unseen.
    fn commands_until_the_repair_is_over(s: &mut LocalSession) {
        let gate = Gate::new();
        for n in 0.. {
            assert!(n < 5, "a command seen holding the terminal left the repair pending:\n{}", screen(s));
            let (first, second, go) = (format!("a{n}"), format!("b{n}"), format!("c{n}"));
            let held = format!("/bin/sh -c 'printf \"w{n}\\n\"; {}'", gate.wait(&go));
            let line = format!("{held}; /usr/bin/printf '{first}\\n{second}\\n'");
            let seen_then_go = |s: &mut LocalSession| {
                assert!(pump_until(s, job_seen), "the session saw the command:\n{}", screen(s));
                gate.open(&go);
            };
            assert!(
                prints_stacked(s, &line, &first, &second, seen_then_go),
                "newline returns the carriage again, repairs {:?}:\n{}",
                s.line_repairs(),
                screen(s)
            );
            if !s.line_repairs().1 {
                return;
            }
        }
    }

    fn killed_in_raw_mode(shell_path: &str, id: u64, signal: libc::c_int) {
        let _env = test_pane_env(shell_path);
        let mut s = shell(id);
        let pid = raw_program(&mut s);
        assert_eq!(s.pty_flags().1 & libc::OPOST, 0, "the program has the terminal raw");
        // bash puts its own settings back, and nothing is repaired
        kill_and_wait(&mut s, pid, signal, shell_path.ends_with("zsh"));
        commands_until_the_repair_is_over(&mut s);
        // and it holds without the session doing anything more
        s.write(b"/usr/bin/printf 'seven\\neight\\n'\r").unwrap();
        assert!(pump_until(&mut s, |s| stacked(s, "seven", "eight")), "later commands too:\n{}", screen(&s));
        let (_, oflag, lflag) = s.pty_flags();
        assert_ne!(oflag & libc::OPOST, 0);
        assert_ne!(lflag & libc::ISIG, 0, "Ctrl-C interrupts again");
    }

    /// A command gone by the time the settings were read is not a
    /// program that chose raw mode, whatever the settings say.
    #[test]
    fn a_job_that_ended_between_the_two_reads_did_not_choose_raw_mode() {
        let (job, shell) = (4242, 4000);
        assert!(super::output::chose_raw(job, false, false, job), "raw, exec'd, still in front");
        assert!(!super::output::chose_raw(job, false, false, shell), "the editor's settings under the job's name");
        assert!(!super::output::chose_raw(job, true, false, job), "canonical is the shell's hand-over");
        assert!(!super::output::chose_raw(job, false, true, job), "not exec'd: raw is the shell's doing");
    }

    /// The report: codex killed by SIGTERM, `ls` staircasing afterwards.
    #[test]
    fn a_raw_program_killed_by_sigterm_does_not_leave_zsh_staircasing() {
        killed_in_raw_mode("/bin/zsh", 0xE1, libc::SIGTERM);
    }

    #[test]
    fn a_raw_program_killed_by_sigkill_does_not_leave_zsh_staircasing() {
        killed_in_raw_mode("/bin/zsh", 0xE2, libc::SIGKILL);
    }

    /// bash puts its own settings back when a job dies by a signal;
    /// nothing here may get in its way.
    #[test]
    fn a_raw_program_killed_under_bash_leaves_the_pane_as_bash_restores_it() {
        killed_in_raw_mode("/bin/bash", 0xE3, libc::SIGTERM);
    }

    /// A machine too busy to look while a command runs. Each command
    /// here starts after the watch Enter sets up is over and is gone
    /// before the next look, so none is given the terminal repaired and
    /// zsh copies the damaged settings again after every one. Three of
    /// them once ended the repair, and the fourth staircased.
    #[test]
    fn commands_that_came_and_went_unseen_do_not_end_the_repair() {
        let _env = test_pane_env("/bin/zsh");
        let mut s = shell_of(0xEA, 60);
        run(&mut s, "zmodload zsh/zselect");
        let pid = raw_program(&mut s);
        kill_and_wait(&mut s, pid, libc::SIGTERM, true);
        let gate = Gate::new();
        let d = gate.0.display();
        for n in 0..6 {
            let (first, second, mark) = (format!("u{n}"), format!("v{n}"), format!("m{n}"));
            // the shell says so and waits in builtins until the session
            // has looked at it there; then the session looks at nothing
            // until the command it runs next has ended and the prompt
            // after it is up
            let wait = format!("while [[ ! -e {d}/{mark} && -d {d} ]]; do zselect -t 1; done");
            let line = format!("print {mark}; {wait}; /usr/bin/printf '{first}\\n{second}\\n'");
            let busy = |s: &mut LocalSession| {
                let marked = |s: &LocalSession| rows(s).iter().any(|r| r.trim() == mark) && !s.line_look_owed();
                assert!(pump_until(s, marked), "the session looked while the shell waited:\n{}", screen(s));
                s.blind(true);
                gate.open(&mark);
                let back = pump_until(s, |s| rows(s).iter().any(|r| r.trim() == second) && shell_back(s));
                s.blind(false);
                assert!(back, "the command ran unseen:\n{}", screen(s));
            };
            assert!(
                prints_stacked(&mut s, &line, &first, &second, busy),
                "unseen command {n} printed as it should, repairs {:?}:\n{}",
                s.line_repairs(),
                screen(&s)
            );
        }
        commands_until_the_repair_is_over(&mut s);
        assert!(
            prints_stacked(&mut s, "/usr/bin/printf 'seven\\neight\\n'", "seven", "eight", |_| {}),
            "and afterwards zsh holds good settings:\n{}",
            screen(&s)
        );
    }

    /// A setting someone asked for stays: `stty` exits 0.
    #[test]
    fn settings_changed_on_purpose_are_left_alone() {
        let _env = test_pane_env("/bin/zsh");
        let mut s = shell(0xE4);
        run(&mut s, "stty -opost -isig");
        assert_eq!(s.pty_flags().1 & libc::OPOST, 0, "stty ran:\n{}", screen(&s));
        run(&mut s, "/usr/bin/true");
        // what is tested: nothing puts the flags back afterwards either,
        // once the session has looked at the prompt after it
        assert!(pump_until(&mut s, |s| !s.line_look_owed()));
        let (_, oflag, lflag) = s.pty_flags();
        assert_eq!(oflag & libc::OPOST, 0, "-opost was asked for");
        assert_eq!(lflag & libc::ISIG, 0, "-isig was asked for");
        assert_eq!(s.line_repairs(), (0, false));
    }

    /// `stty -opost` as the second command after a kill: the repair
    /// ended with the first, and has no say over this.
    #[test]
    fn a_setting_asked_for_after_the_repair_is_not_undone() {
        let _env = test_pane_env("/bin/zsh");
        let mut s = shell(0xE6);
        let pid = raw_program(&mut s);
        kill_and_wait(&mut s, pid, libc::SIGTERM, true);
        commands_until_the_repair_is_over(&mut s);
        run(&mut s, "stty -opost");
        assert_eq!(s.pty_flags().1 & libc::OPOST, 0, "stty ran:\n{}", screen(&s));
        run(&mut s, "/usr/bin/true");
        // what is tested: nothing puts the flag back afterwards either,
        // once the session has looked at the prompt after it
        assert!(pump_until(&mut s, |s| !s.line_look_owed()));
        assert_eq!(s.pty_flags().1 & libc::OPOST, 0, "-opost was asked for");
        assert_eq!(s.line_repairs(), (1, false));
    }

    /// A builtin runs no job, so zsh keeps its damaged copy through it:
    /// the repair has to outlast every `cd` to reach the command after.
    #[test]
    fn builtins_typed_first_do_not_use_the_repair_up() {
        let _env = test_pane_env("/bin/zsh");
        let mut s = shell(0xE7);
        let pid = raw_program(&mut s);
        kill_and_wait(&mut s, pid, libc::SIGTERM, true);
        for _ in 0..5 {
            run(&mut s, "cd /");
            assert!(s.line_repairs().1, "zsh still holds the damaged settings");
        }
        s.write(b"/usr/bin/printf 'one\\ntwo\\n'\r").unwrap();
        assert!(pump_until(&mut s, |s| stacked(s, "one", "two")), "newline returns the carriage:\n{}", screen(&s));
    }

    /// zsh writes the terminal's settings twice within microseconds for
    /// a line that runs no job. A repair written between the two undid
    /// the second, and the editor was left reading a canonical, echoing
    /// terminal: the next line showed twice and ran unrepaired.
    #[test]
    fn empty_lines_after_a_kill_leave_the_prompt_its_line_editor() {
        let _env = test_pane_env("/bin/zsh");
        let mut s = shell_of(0xE8, 100);
        let pid = raw_program(&mut s);
        kill_and_wait(&mut s, pid, libc::SIGTERM, true);
        for _ in 0..60 {
            // a person's pace, and a clock rather than a state: zsh is
            // slow enough between its two writes for the repair to see
            // the first only once the machine has idled. Typing as soon
            // as zsh is asleep in its read hides the lost write
            // (measured)
            pump_for(&mut s, Duration::from_millis(30));
            run(&mut s, "");
            // an empty line runs no job: zsh keeps its damaged copy, and
            // a repair that ended would leave the next lines testing nothing
            assert!(s.line_repairs().1, "zsh still holds the damaged settings");
        }
    }

    mod codex_exit;
    mod codex_switch;
    mod failed_exit;
    mod gate;
    mod measure;

    mod unseen;

    /// A script the shell's own program runs has called exec like any
    /// other command; only a child that has not is still the shell's.
    #[test]
    fn a_process_is_the_shells_own_until_it_calls_exec() {
        use std::process::Command;
        // SAFETY: the child only waits to be killed; it runs none of
        // this process's code past the fork.
        let forked = unsafe { libc::fork() };
        if forked == 0 {
            // SAFETY: async-signal-safe calls in the forked child.
            unsafe {
                libc::pause();
                libc::_exit(0);
            }
        }
        assert!(forked > 0);
        let own_image = super::exits::not_execed(forked);
        // SAFETY: the child this test forked.
        unsafe {
            libc::kill(forked, libc::SIGKILL);
            libc::waitpid(forked, std::ptr::null_mut(), 0);
        }
        assert!(own_image, "forked and nothing else");
        let mut other = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        assert!(!super::exits::not_execed(other.id() as libc::pid_t), "another program");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// A group counts as ended only when nobody is left in it: a leader
    /// that has exited with another process of the group still running
    /// (`false | vim`) has not, and that process may hold the terminal
    /// in a mode it chose.
    #[test]
    fn a_group_has_ended_only_when_every_process_in_it_has() {
        use std::os::unix::process::CommandExt;
        use std::process::Command;
        let exited = |pid: libc::pid_t| {
            // SAFETY: waits for a child of this test to exit and leaves
            // it unreaped, as the shell's job still is when it is seen.
            let rc = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT)
            };
            assert_eq!(rc, 0);
        };
        let mut running = Command::new("/bin/sleep").arg("30").process_group(0).spawn().unwrap();
        let pid = running.id() as libc::pid_t;
        assert!(!super::exits::ended(pid), "a running program");
        running.kill().unwrap();
        exited(pid);
        assert!(super::exits::ended(pid), "exited and not reaped yet");
        running.wait().unwrap();
        assert!(super::exits::ended(pid), "reaped: nobody is left");

        let mut leader =
            Command::new("/bin/sh").args(["-c", "/bin/sleep 30 & exit 0"]).process_group(0).spawn().unwrap();
        let group = leader.id() as libc::pid_t;
        exited(group);
        assert!(!super::exits::ended(group), "the leader is gone, a process of its group is not");
        // SAFETY: the group this test started; its leader is not reaped
        // yet, so the id cannot have been given to anything else.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !super::exits::ended(group) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(super::exits::ended(group), "and once that one has exited too");
        leader.wait().unwrap();
    }
}
