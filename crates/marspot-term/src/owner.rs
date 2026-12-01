//! Which process answers for the app's sessions.
//!
//! macOS puts an app launch and everything it starts into one
//! coalition, for life, and LaunchServices holds one registered
//! application answerable for a coalition's members.  A coalition whose
//! application is gone belongs to the next program that registers from
//! inside it: a stranger started in a pane then has every session
//! listed as its own, and quitting it from the Dock signals them all.
//! So the app's shell stays for as long as a session does, and writes
//! here who it is.  A session reads it to know whose exit to watch for,
//! and what to start when that process dies without leaving one behind:
//! only a member of a coalition can start another member.
//!
//! One file in the state root, rewritten in place so that a watcher's
//! descriptor keeps seeing it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Set for a shell that is to come up with no window and no Dock icon,
/// only answering for the sessions.
pub const RESIDENT_ENV: &str = "MARSPOT_RESIDENT";

/// Its value when a session started that shell, after the one that
/// answered died.
pub const RESIDENT_STARTED: &str = "started";

/// Set, to the pid it takes over from, for a shell a session started
/// because a shell outside the sessions' coalition asked for one in it.
pub const HEIR_ENV: &str = "MARSPOT_HEIR_OF";

/// What kind of process answers for the sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// The app's shell.  When it dies a session starts another.
    #[default]
    Shell,
    /// A process that hosts sessions with the app's library and no
    /// app: it is not a member of the sessions' coalition and is never
    /// started by a session.  Its sessions only wait for it to attach
    /// again.
    Embed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub kind: Kind,
    pub pid: i32,
    /// Unknown when the system would not say.
    pub coalition: Option<u64>,
    /// What a session starts to get another shell; for a host, the
    /// executable it runs, every symbolic link resolved.
    pub exe: PathBuf,
    /// When the process started, microseconds since the epoch.  Written
    /// for a host only: with the path it tells the host from a later
    /// process that got its pid.
    pub start_us: Option<u64>,
    /// Set by a shell that found the sessions in a coalition that is
    /// not its own: it asks for a shell to be started there and will
    /// leave when one answers.
    pub heir_in: Option<u64>,
    /// Whether that heir is to come up with no window.
    pub heir_resident: bool,
    /// What the shell that asks hands its heir, as environment.
    pub heir_env: Vec<(String, String)>,
}

pub fn path() -> PathBuf {
    crate::paths::state_root().join("owner")
}

/// Where an heir says it is waiting for the lock.
pub fn heir_path() -> PathBuf {
    crate::paths::state_root().join("owner.heir")
}

/// Sessions take turns here to start a shell, and its starts are
/// counted here.
pub fn spawn_lock_path() -> PathBuf {
    crate::paths::state_root().join("owner.spawn")
}

/// Where the app's bundle is, written by a shell that was started from
/// it and by an install.  A shell that runs an image outside the bundle
/// (an update) and a session both find the bundle through it.
pub fn bundle_file() -> PathBuf {
    crate::paths::state_root().join("bundle")
}

/// The app bundle `exe` is the main executable of, if it is in one.
pub fn bundle_of(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.ends_with("MacOS") && contents.ends_with("Contents") && bundle.extension().is_some_and(|e| e == "app"))
        .then_some(bundle)
}

/// `exe` with every symbolic link on the way to it resolved.
/// LaunchServices matches a process to the earlier instances of its
/// app by the path it was started with, as text: an instance it
/// started itself has the resolved path, and a shell started as
/// `/tmp/…/Marspot.app/…` beside it was measured to be taken for
/// another application's process when the dead records of the app
/// were handed on.
pub fn resolved(exe: &Path) -> PathBuf {
    exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf())
}

/// The main executable of the bundle on file, when it is there.
pub fn installed_shell() -> Option<PathBuf> {
    let text = std::fs::read_to_string(bundle_file()).ok()?;
    let exe = resolved(&Path::new(text.trim()).join("Contents/MacOS/marspot-shell"));
    (bundle_of(&exe).is_some() && exe.is_file()).then_some(exe)
}

/// What to start for another shell, given what the record names.
/// LaunchServices takes a process for the app by the file it was
/// started from: a shell started from a copy outside the bundle is
/// listed under the copy's name, with a Dock tile of its own, and
/// opening the app starts a second one beside it.  So a recorded path
/// outside any bundle gives way to the bundle on file.
pub fn shell_to_start(recorded: &Path) -> PathBuf {
    if bundle_of(recorded).is_some() {
        return resolved(recorded);
    }
    installed_shell().unwrap_or_else(|| recorded.to_path_buf())
}

impl Record {
    /// The record of a host process `pid` running `exe`, with its start
    /// time as the system gives it now.  It names no coalition, so a
    /// session too old to know the kind finds no shell of its coalition
    /// gone and starts nothing either.
    pub fn embed(pid: i32, exe: &Path) -> Record {
        Record {
            kind: Kind::Embed,
            pid,
            coalition: None,
            exe: resolved(exe),
            start_us: crate::platform::pid_start_us(pid),
            heir_in: None,
            heir_resident: false,
            heir_env: Vec::new(),
        }
    }

    pub fn encode(&self) -> String {
        let num = |v: Option<u64>| v.map_or_else(String::new, |c| c.to_string());
        let env: String = self.heir_env.iter().map(|(k, v)| format!("heir_env.{k}={v}\n")).collect();
        // a shell's record reads as it always has; a host's never names a
        // coalition or an heir, whatever the caller set, so no reader of
        // any age starts a shell for it
        let (kind, coalition, heir_in, heir_resident) = match self.kind {
            Kind::Shell => (String::new(), num(self.coalition), num(self.heir_in), self.heir_resident),
            Kind::Embed => (format!("kind=embed\nstart={}\n", num(self.start_us)), String::new(), String::new(), false),
        };
        format!(
            "{kind}pid={}\ncoalition={coalition}\nheir_in={heir_in}\nheir_resident={}\n{env}exe={}\n",
            self.pid,
            u8::from(heir_resident),
            self.exe.display()
        )
    }

    /// `None` for text that is not a whole record: a reader can catch
    /// the file between its truncation and its write.  A kind this
    /// build does not know is no record either: nothing is started for
    /// a process it cannot tell apart.
    pub fn parse(text: &str) -> Option<Record> {
        let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('='));
        let exe = field("exe")?;
        if exe.is_empty() || !text.ends_with('\n') {
            return None;
        }
        let kind = match field("kind") {
            None => Kind::Shell,
            Some("embed") => Kind::Embed,
            Some(_) => return None,
        };
        Some(Record {
            kind,
            pid: field("pid")?.parse().ok()?,
            coalition: field("coalition")?.parse().ok(),
            start_us: field("start").and_then(|v| v.parse().ok()),
            heir_in: field("heir_in")?.parse().ok(),
            heir_resident: field("heir_resident")? == "1",
            heir_env: text
                .lines()
                .filter_map(|l| l.strip_prefix("heir_env.")?.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            exe: exe.into(),
        })
    }

    pub fn read() -> Option<Record> {
        Record::parse(&std::fs::read_to_string(path()).ok()?)
    }

    pub fn write(&self) -> io::Result<()> {
        let path = path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // one write: a reader sees nothing or all of it
        std::fs::File::create(path)?.write_all(self.encode().as_bytes())
    }

    /// Whether the process named is still there and still runs what
    /// the record says: a pid outlives its process in a file.  A shell
    /// is told by its executable's name; a host, which may be an
    /// interpreter many processes run, by its start time and the whole
    /// path of its executable.
    ///
    /// The path is read from the running process, so a host whose
    /// executable was moved or replaced after it started (an in-place
    /// update of the program that links the library) reads as another
    /// process and so as gone.  The rule that keeps that from losing the
    /// host: a host writes its record when it attaches, and writes it
    /// again whenever it sees its own executable renamed or replaced.
    pub fn alive(&self) -> bool {
        // SAFETY: signal 0 only asks whether the pid exists.
        if self.pid <= 0 || unsafe { marspot_sys::kill(self.pid, 0) } != 0 {
            return false;
        }
        match self.kind {
            Kind::Shell => crate::platform::pid_exe_name(self.pid).as_deref() == Some("marspot-shell"),
            Kind::Embed => {
                self.start_us.is_some()
                    && crate::platform::pid_start_us(self.pid) == self.start_us
                    && crate::platform::pid_exe_path(self.pid).is_some_and(|p| resolved(&p) == self.exe)
            }
        }
    }
}

/// The owner of the coalition `coalition`, for a log line: the shell on
/// record when it is alive and in that coalition, or the host on record
/// when it is alive, wherever it runs.
pub fn owner_of(coalition: Option<u64>, record: Option<&Record>) -> Option<i32> {
    let r = record?;
    let ours = r.kind == Kind::Embed || (coalition.is_some() && r.coalition == coalition);
    (ours && r.alive()).then_some(r.pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Record {
        Record {
            kind: Kind::Shell,
            pid: 4242,
            coalition: Some(7239),
            exe: "/A B/Marspot.app/Contents/MacOS/marspot-shell".into(),
            start_us: None,
            heir_in: None,
            heir_resident: false,
            heir_env: Vec::new(),
        }
    }

    #[test]
    fn only_a_main_executable_names_its_bundle() {
        let p = Path::new;
        assert_eq!(bundle_of(p("/A B/Marspot.app/Contents/MacOS/marspot-shell")), Some(p("/A B/Marspot.app")));
        assert_eq!(bundle_of(p("/s/binaries/current/marspot-shell")), None);
        assert_eq!(bundle_of(p("/w/target/release/marspot-shell")), None);
    }

    #[test]
    fn a_record_reads_back_as_written() {
        let mut r = sample();
        assert_eq!(Record::parse(&r.encode()), Some(r.clone()));
        r.heir_in = Some(1178);
        r.heir_resident = true;
        r.coalition = None;
        r.heir_env = vec![("MARSPOT_RESTORE_FRAME".into(), "10,20,800,600".into()), ("MARSPOT_UPDATE_WAITING".into(), "1".into())];
        assert_eq!(Record::parse(&r.encode()), Some(r));
        // as written by a shell from before an heir was handed anything
        let old = Record::parse("pid=1\ncoalition=2\nheir_in=2\nheir_resident=0\nexe=/x/marspot-shell\n").unwrap();
        assert_eq!(old.heir_env, vec![]);
    }

    #[test]
    fn a_host_record_reads_back_and_a_shell_record_is_unchanged() {
        let mut host = Record::embed(77, Path::new("/opt/host/bin/hostd"));
        host.start_us = Some(1_700_000_000_123_456);
        assert_eq!(Record::parse(&host.encode()), Some(host.clone()));
        assert!(host.encode().starts_with("kind=embed\nstart=1700000000123456\n"));
        assert_eq!(host.coalition, None, "a session that does not know the kind starts nothing for it");
        let shell = sample().encode();
        assert!(!shell.contains("kind=") && !shell.contains("start="), "a shell's record is what older readers know");
        let future = format!("kind=other\n{}", sample().encode());
        assert_eq!(Record::parse(&future), None, "a kind this build does not know");
    }

    /// Whatever a caller sets, a host's record names no coalition and no
    /// heir: an older session reading it can never start a shell.
    #[test]
    fn owner_embed_a_host_record_never_names_a_coalition_or_an_heir() {
        let mut host = Record::embed(77, Path::new("/opt/host/bin/hostd"));
        host.coalition = Some(7239);
        host.heir_in = Some(7239);
        host.heir_resident = true;
        let text = host.encode();
        assert!(text.contains("\ncoalition=\nheir_in=\nheir_resident=0\n"), "{text}");
        let back = Record::parse(&text).unwrap();
        assert_eq!((back.coalition, back.heir_in, back.heir_resident), (None, None, false));
    }

    /// A host is the owner wherever it runs, while it runs what it named.
    #[test]
    fn owner_embed_a_live_host_owns_its_sessions_in_any_coalition() {
        let me = std::process::id() as i32;
        let exe = crate::platform::pid_exe_path(me).unwrap();
        let host = Record::embed(me, &exe);
        assert!(host.start_us.is_some());
        assert!(host.alive());
        assert_eq!(owner_of(Some(1), Some(&host)), Some(me));
        assert_eq!(owner_of(None, Some(&host)), Some(me));
        let other = Record::embed(me, Path::new("/opt/host/bin/not-this-one"));
        assert!(!other.alive(), "the pid runs something else now");
        let mut shell = sample();
        shell.pid = me;
        assert!(!shell.alive(), "this test is no shell");
    }

    /// The pid and the executable are the host's, but the process
    /// started at another time: another run of the same program got the
    /// pid, and it is not the host.
    #[test]
    fn owner_embed_a_reused_pid_running_the_same_program_is_not_the_host() {
        let me = std::process::id() as i32;
        let exe = crate::platform::pid_exe_path(me).unwrap();
        let mut host = Record::embed(me, &exe);
        assert!(host.alive());
        host.start_us = host.start_us.map(|s| s - 1_000_000);
        assert!(!host.alive(), "started a second earlier than this process");
        assert_eq!(owner_of(None, Some(&host)), None);
        host.start_us = None;
        assert!(!host.alive(), "a host record without a start time names no process");
        let read = Record::parse(&Record::embed(me, &exe).encode()).unwrap();
        assert!(read.alive(), "as read back from the file");
    }

    #[test]
    fn a_file_caught_half_written_is_no_record() {
        let text = sample().encode();
        assert_eq!(Record::parse(""), None);
        assert_eq!(Record::parse(&text[..text.len() - 1]), None, "the last line is not finished");
        assert_eq!(Record::parse("pid=1\ncoalition=2\nheir_in=\nheir_resident=0\n"), None, "nothing to start");
    }

    #[test]
    fn only_a_live_shell_in_the_same_coalition_is_the_owner() {
        let dead = sample();
        assert_eq!(owner_of(Some(7239), Some(&dead)), None, "pid 4242 is no shell of ours");
        assert_eq!(owner_of(Some(7239), None), None);
        assert_eq!(owner_of(None, Some(&dead)), None);
    }
}
