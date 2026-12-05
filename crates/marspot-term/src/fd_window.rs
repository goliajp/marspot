//! For tests: what children started from another thread find while a
//! descriptor sits between its creation and `FD_CLOEXEC`.

use std::os::fd::RawFd;
use std::process::{Command, Stdio};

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
    let mut sh = Command::new("/bin/sh");
    // the shell's own test, not `ls /dev/fd`: ls opens the directory on
    // the lowest free number, which can be the very one looked for
    sh.arg("-c").arg(format!("[ -e /dev/fd/{fd} ] && printf open; true"));
    let out = if launched {
        crate::launch::output(&sh)
    } else {
        sh.stdin(Stdio::null()).output()
    };
    out.expect("/bin/sh runs").stdout == b"open"
}
