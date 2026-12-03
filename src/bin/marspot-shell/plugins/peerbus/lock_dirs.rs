//! Taking back what earlier builds wrote into Claude Code's lock
//! directories.
//!
//! Claude Code holds the directory `~/.claude-profile-N.lock` while it
//! renews the login of account N, and gives it back with `rmdir`.
//! Builds before this one took it for an account's directory and put
//! settings and skills in it, after which the `rmdir` fails and the
//! directory stays.  Only that is undone, and only where everything in
//! the directory is shown by its content to be ours: one other entry,
//! and all of it stays.  The directory itself is Claude Code's, which
//! removes it at its next renewal once it is empty.
//!
//! A temp file that a crash of one of marspot's own writers left there
//! (`.marspot-settings-*.tmp`, `.SKILL.md.*.tmp`) counts as foreign as
//! well, and keeps that directory as it is for good: it may hold half a
//! text, which no comparison shows to be ours.
//!
//! Held is a matter of age: the holder sets the directory's mtime every
//! 5 seconds, and the others take a lock not touched for 60 to be
//! abandoned.  Removing an entry sets the mtime as well, which would
//! make the lock look held for a minute, so it is put back, through a
//! descriptor opened before anything is removed: should Claude Code
//! have made the directory anew meanwhile, the new one is not touched.

use std::fs::{self, File, FileTimes};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use marspot_peer::json::{self, Value, obj};
use marspot_term::agent::AgentKind;
use marspot_term::lx_info;

use super::claude_hooks::{command_of, pretty, with_hooks};
use crate::plugins::{claudecode, skills};

/// Twice the age at which Claude Code takes a lock to be abandoned.
const HELD: Duration = Duration::from_secs(120);
/// How many looks a lock that stays held is given.
const LOOKS: u8 = 60;
/// Every set of hook entries written up to shell 0.7.1329, the last
/// build that wrote into lock directories.  Frozen, and so not taken
/// from what is written today.
const PAST_HOOKS: [&[(&str, &str)]; 3] = [
    &[("PreToolUse", "SendMessage"), ("PostToolUse", "ListAgents")],
    &[("PreToolUse", "SendMessage"), ("PostToolUse", "ListAgents"), ("Stop", "")],
    &[("PreToolUse", "SendMessage"), ("PostToolUse", "ListAgents|SendMessage"), ("Stop", "")],
];
/// Nothing marspot wrote there is near this long.
const LONGEST: u64 = 64 * 1024;

/// The clean-up of one run of the shell: once over every lock
/// directory, and again only over those held at the time.
#[derive(Default)]
pub(super) struct Sweep {
    looks: u8,
    held: Vec<PathBuf>,
}

impl Sweep {
    pub(super) fn reconcile(&mut self) {
        // a sandbox shares the developer's HOME
        if self.looks >= LOOKS || std::env::var_os("MARSPOT_DEV_SANDBOX").is_some() {
            return;
        }
        let Some(home) = std::env::var_os("HOME") else { return };
        for note in self.look(Path::new(&home), SystemTime::now()) {
            lx_info!("peerbus.lock_dirs", &note);
        }
    }

    /// One look, and the lines worth logging.
    fn look(&mut self, home: &Path, now: SystemTime) -> Vec<String> {
        if self.looks >= LOOKS {
            return Vec::new();
        }
        let dirs = if self.looks == 0 { lock_dirs(home) } else { std::mem::take(&mut self.held) };
        self.looks += 1;
        let mut notes = Vec::new();
        for dir in dirs {
            match clean(&dir, now) {
                Ok(Cleaned::Nothing) => {}
                Ok(Cleaned::Held) => self.held.push(dir),
                Ok(Cleaned::Foreign(entry)) => notes.push(format!("{}: {} is not marspot's; all of it left as it is", dir.display(), entry.display())),
                Ok(Cleaned::Removed(n)) => notes.push(format!("{}: {n} files an earlier marspot had written there removed", dir.display())),
                // Claude Code removed it just now
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => notes.push(format!("{}: {e}", dir.display())),
            }
        }
        if self.held.is_empty() {
            self.looks = LOOKS;
        }
        notes
    }
}

/// The lock directory of every numbered Claude account there is or was.
fn lock_dirs(home: &Path) -> Vec<PathBuf> {
    let lock_of = |name: &str| AgentKind::Claude.profile_number(name.strip_suffix(".lock")?);
    let mut out: Vec<PathBuf> = fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().and_then(lock_of).is_some() && e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    marspot_sort::all(&mut out);
    out
}

#[derive(Debug, PartialEq)]
enum Cleaned {
    Nothing,
    Held,
    /// The entry that is not ours.
    Foreign(PathBuf),
    Removed(usize),
}

fn clean(dir: &Path, now: SystemTime) -> io::Result<Cleaned> {
    let lock = File::open(dir)?;
    if fs::read_dir(dir)?.next().is_none() {
        return Ok(Cleaned::Nothing);
    }
    let touched = lock.metadata()?.modified()?;
    // one touched ahead of the clock is held too: taking a lock does that
    if now.duration_since(touched).is_ok_and(|age| age > HELD) {
        let mut ours = Ours::default();
        if let Some(entry) = ours.list(dir)? {
            return Ok(Cleaned::Foreign(entry));
        }
        if lock.metadata()?.modified()? == touched {
            let removed = ours.remove();
            lock.set_times(FileTimes::new().set_modified(touched))?;
            return removed.map(Cleaned::Removed);
        }
    }
    Ok(Cleaned::Held)
}

/// What is in a lock directory, all of it marspot's.
#[derive(Default)]
struct Ours {
    files: Vec<PathBuf>,
    /// A directory after the one it is in.
    dirs: Vec<PathBuf>,
}

impl Ours {
    /// Every entry under the lock directory `dir`, or the first that is
    /// not marspot's.
    fn list(&mut self, dir: &Path) -> io::Result<Option<PathBuf>> {
        for e in fs::read_dir(dir)? {
            let e = e?;
            let (path, kind) = (e.path(), e.file_type()?);
            let foreign = match e.file_name().to_str() {
                Some("settings.json") if kind.is_file() && read(&path)?.is_some_and(|b| is_our_settings(&b)) => {
                    self.files.push(path);
                    None
                }
                Some("skills") if kind.is_dir() => self.list_skills(path)?,
                _ => Some(path),
            };
            if foreign.is_some() {
                return Ok(foreign);
            }
        }
        Ok(None)
    }

    fn list_skills(&mut self, dir: PathBuf) -> io::Result<Option<PathBuf>> {
        self.dirs.push(dir.clone());
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let (skill_dir, skill) = (e.path(), e.file_name());
            let Some(skill) = skill.to_str().filter(|s| skills::is_skill(s)) else { return Ok(Some(skill_dir)) };
            if !e.file_type()?.is_dir() {
                return Ok(Some(skill_dir));
            }
            self.dirs.push(skill_dir.clone());
            for f in fs::read_dir(&skill_dir)? {
                let f = f?;
                let (path, name) = (f.path(), f.file_name());
                let wrote = |b: Vec<u8>| name.to_str().is_some_and(|n| skills::wrote(skill, n, &b));
                if !f.file_type()?.is_file() || !read(&path)?.is_some_and(wrote) {
                    return Ok(Some(path));
                }
                self.files.push(path);
            }
        }
        Ok(None)
    }

    /// How many files went.  A directory goes only when that empties it.
    fn remove(self) -> io::Result<usize> {
        for f in &self.files {
            fs::remove_file(f)?;
        }
        for d in self.dirs.iter().rev() {
            fs::remove_dir(d)?;
        }
        Ok(self.files.len())
    }
}

/// The file's bytes; None for one longer than any of ours.
fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    if fs::symlink_metadata(path)?.len() > LONGEST { Ok(None) } else { fs::read(path).map(Some) }
}

/// Whether the settings are, byte for byte, what marspot writes where
/// there were none: the peer hooks, the status line, or both.  Only the
/// path of the program differs from one install to another, so it is
/// read from the file and the text is made again around it.
fn is_our_settings(bytes: &[u8]) -> bool {
    is_settings_with(bytes, &PAST_HOOKS)
}

/// The same, with the hooks one of `sets`.
fn is_settings_with(bytes: &[u8], sets: &[&[(&str, &str)]]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    let Ok(v) = json::parse(text) else { return false };
    let mut base = obj([]);
    if let Some(line) = v.get("statusLine") {
        let Some(bin) = program(line, "marspot-shell") else { return false };
        let command = claudecode::hook_command(&bin, "");
        base.set("statusLine", obj([("type", Value::from("command")), ("command", Value::from(command.as_str()))]));
    }
    let same = |v: &Value| text == format!("{}\n", pretty(v));
    if v.get("hooks").is_none() {
        return same(&base);
    }
    let first = v.at(&["hooks", "PreToolUse"]).and_then(|l| l.arr().first()?.get("hooks")?.arr().first());
    let Some(bin) = first.and_then(|h| program(h, "marspot-peer")) else { return false };
    sets.iter().any(|hooks| {
        let mut again = base.clone();
        with_hooks(&mut again, hooks, &command_of(&bin));
        same(&again)
    })
}

/// The program a `{"type":"command"}` entry runs, when it is a full
/// path ending in `name`.
fn program(entry: &Value, name: &str) -> Option<PathBuf> {
    let bin = PathBuf::from(claudecode::sh_split(entry.str_at("command")?).into_iter().next()?);
    (bin.is_absolute() && bin.ends_with(name)).then_some(bin)
}

#[cfg(test)]
#[path = "lock_dirs_tests.rs"]
mod tests;
