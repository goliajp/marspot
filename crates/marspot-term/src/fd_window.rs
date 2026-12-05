//! For tests: what children started from another thread find while a
//! descriptor sits between its creation and `FD_CLOEXEC`.

use std::os::fd::RawFd;
use std::process::{Command, Stdio};

/// Perl defining `is_open($n)`: whether descriptor `$n` is open in the
/// process that runs it.
///
/// Asked of `dup`, never of a stat of `/dev/fd/$n`: devfs keeps one node
/// per number for every process, and a lookup of that number in any
/// other process resets the node's type between this one's lookup and
/// its stat, which then fails with EBADF on an open descriptor.
pub const IS_OPEN_PL: &str = "use POSIX ();\nsub is_open { my $d = POSIX::dup($_[0]); defined $d && POSIX::close($d) }\n";

/// Whether each kind of child found the descriptor open.
#[derive(Debug, PartialEq, Eq)]
pub struct Seen {
    /// A child std spawns as it is: true shows the window is real.
    pub plain: bool,
    /// A child started through `launch`.
    pub launched: bool,
}

/// Run `create`, which calls `between(fd)` while `fd` sits in its window
/// (or, for a descriptor made close-on-exec at once, while it is open).
/// `between` returns only after both children have looked, so both
/// started inside the window: nothing here depends on timing.
pub fn child_inside_window(create: impl FnOnce(&mut dyn FnMut(RawFd))) -> Seen {
    let mut seen = None;
    create(&mut |fd| {
        let looked = std::thread::spawn(move || (looks(fd, false), looks(fd, true)));
        let (plain, launched) = looked.join().expect("the looking thread");
        seen = Some(Seen { plain, launched });
    });
    seen.expect("create calls between")
}

fn looks(fd: RawFd, launched: bool) -> bool {
    let mut probe = Command::new("/usr/bin/perl");
    // not `ls /dev/fd`: ls opens the directory on the lowest free
    // number, which can be the very one looked for.  The answer is the
    // exit status: a piped stream would make the launcher take the exec
    // lock, which the creation being looked into holds
    probe.arg("-e").arg(format!("{IS_OPEN_PL}exit(is_open({fd}) ? 0 : 1)"));
    let status = if launched {
        let quiet = crate::launch::Opts::stdio(crate::launch::Io::Null, crate::launch::Io::Null, crate::launch::Io::Null);
        crate::launch::spawn(&probe, &quiet).and_then(|mut c| c.wait())
    } else {
        probe.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()
    };
    status.expect("perl runs").success()
}
