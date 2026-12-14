//! Claude Code's `crossSessionInbound` setting, put at "accept" once in
//! every Claude Code settings file of this machine's accounts.
//!
//! Left unset, Claude Code holds a message from another session for
//! the person to approve whenever the sender's permission class
//! (`bypass` or `prompting`) differs from the receiving session's, or
//! the sender states none while the receiver bypasses prompts: a
//! helper's result or a peer's answer then waits in a dialog in a pane
//! nobody may be looking at.  "accept" is the value Claude Code itself
//! names for delivering those without review.
//!
//! A file that already names a value is the person's choice and stays
//! as it is, and one the key was taken out of is left without it
//! (`claude_inbound_seen`).  A project's `settings.json` or `settings.local.json` in
//! its `.claude` directory may only tighten the user's value in
//! Claude Code, so one that sets anything but "accept" holds every
//! message in sessions started there; those files are reported, never
//! edited.  The machine's managed settings outrank every other file;
//! one that sets anything but "accept" is reported the same way and
//! never written.  So is a configuration profile installed by device
//! management for Claude Code's preferences domain, which outranks the
//! managed settings files.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use marspot_peer::json::{self, Value};

use crate::plugins::claudecode::Replaced;

use super::claude_hooks::{pretty, reports_turn_start};
use super::claude_inbound_seen::{Mark, Seen};

pub(super) const KEY: &str = "crossSessionInbound";
const ACCEPT: &str = "accept";
/// Merges tried while another writer keeps changing the file.
const ATTEMPTS: usize = 3;

/// The working directories of the Claude sessions seen in panes, for
/// the project settings check; the oldest goes once the list is full.
static PROJECTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
const MAX_PROJECTS: usize = 256;
/// Where Claude Code reads the machine's managed settings on macOS.
const MANAGED_DIR: &str = "/Library/Application Support/ClaudeCode";
/// Where macOS puts the preferences a configuration profile manages:
/// the machine's at the top, each user's in a directory of their name.
const MANAGED_PREFS_DIR: &str = "/Library/Managed Preferences";
/// Claude Code's preferences domain; a profile for it uses the keys of
/// `managed-settings.json`, at the top of the plist.
const PROFILE_DOMAIN: &str = "com.anthropic.claudecode";
/// A managed plist larger than this is not read.
const MAX_PROFILE_BYTES: u64 = 1 << 20;

/// The user settings brought to "accept" where they never named
/// anything, and what the project settings of the sessions seen say.
/// Returns lines worth logging, and the files settled enough for hooks:
/// those holding the key or marspot's hooks, or with a line in the
/// record.  Runs before the hooks of the same pass go in, so an entry
/// found here was left by an earlier one.
pub(super) fn reconcile() -> (Vec<String>, Vec<PathBuf>) {
    let mut notes = Vec::new();
    let mut cleared = Vec::new();
    // a sandbox shares the developer's HOME, and these are the
    // developer's own settings
    if std::env::var_os("MARSPOT_DEV_SANDBOX").is_none() {
        let files = crate::plugins::claudecode::cc_settings_files();
        let record = super::records::private_dir().map(|d| d.join("claude-inbound.tsv"));
        let mut seen = record.as_ref().ok().map(|f| Seen::load(f));
        for path in files {
            let note = match &mut seen {
                Some(seen) => reconcile_file(&path, seen),
                None => Some(format!("{KEY} left out, no directory for its record: {}", record.as_ref().err().map_or_else(String::new, ToString::to_string))),
            };
            if let Some(note) = note {
                notes.push(format!("{}: {note}", path.display()));
            }
            if settled(&path, seen.as_ref()) {
                cleared.push(path);
            }
        }
    }
    let dirs = PROJECTS.lock().unwrap_or_else(|p| p.into_inner()).clone();
    notes.extend(project_notes(&dirs));
    notes.extend(managed_notes(Path::new(MANAGED_DIR)));
    let user = std::env::var("USER").ok();
    notes.extend(profile_notes(Path::new(MANAGED_PREFS_DIR), user.as_deref()));
    (notes, cleared)
}

/// Hooks may go into `path`: a later look at it cannot take them for
/// the trace of a key that was taken out.
fn settled(path: &Path, seen: Option<&Seen>) -> bool {
    if seen.is_some_and(|s| matches!(s.get(path), Ok(Some(_)))) {
        return true;
    }
    let v = std::fs::read_to_string(path).ok().and_then(|t| json::parse(&t).ok());
    v.is_some_and(|v| v.get(KEY).is_some() || reports_turn_start(&v))
}

/// One line for each plist of Claude Code's domain under `dir`, the
/// machine's and `user`'s, that sets the key to anything but "accept"
/// or that Claude Code could not read either.
pub(super) fn profile_notes(dir: &Path, user: Option<&str>) -> Vec<String> {
    let name = format!("{PROFILE_DOMAIN}.plist");
    let user_file = user.filter(|u| !u.is_empty() && !u.contains('/') && *u != "." && *u != "..").map(|u| dir.join(u).join(&name));
    [Some(dir.join(&name)), user_file]
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let what = match profile_value(&f)? {
                Ok(set) => format!("{KEY} is {set} in a configuration profile, which outranks every settings file; Claude sessions here hold messages from other sessions for approval and marspot cannot change it"),
                Err(why) => format!("a configuration profile for Claude Code that cannot be read ({why}); {KEY} there is unknown and marspot cannot change it"),
            };
            Some(format!("{}: {what}", f.display()))
        })
        .collect()
}

/// The key's value in the managed plist `f`, as JSON, when it is set
/// to anything but "accept"; why the file cannot be read when it is
/// there but is not a plist holding an object.  The plist, often in
/// binary form, is converted by the system's `plutil`, the converter
/// Claude Code names for it, so both read the same file the same way.
fn profile_value(f: &Path) -> Option<Result<String, String>> {
    let meta = match std::fs::metadata(f) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(e.to_string())),
    };
    if !meta.is_file() {
        return Some(Err("not a file".to_string()));
    }
    if meta.len() > MAX_PROFILE_BYTES {
        return Some(Err(format!("{} bytes, more than {MAX_PROFILE_BYTES}", meta.len())));
    }
    let out = match marspot_term::launch::output(std::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-", "--"]).arg(f)) {
        Ok(out) => out,
        Err(e) => return Some(Err(format!("plutil: {e}"))),
    };
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Some(Err(format!("plutil: {}", why.trim())));
    }
    let v = match std::str::from_utf8(&out.stdout).ok().and_then(|t| json::parse(t).ok()) {
        Some(v @ Value::Obj(_)) => v,
        _ => return Some(Err("not an object".to_string())),
    };
    v.get(KEY).filter(|x| x.str() != Some(ACCEPT)).map(|x| Ok(x.to_json()))
}

/// One line for each managed settings file in `dir`
/// (`managed-settings.json` and the files of `managed-settings.d`)
/// that sets the key to anything but "accept".
pub(super) fn managed_notes(dir: &Path) -> Vec<String> {
    let mut files = vec![dir.join("managed-settings.json")];
    if let Ok(entries) = std::fs::read_dir(dir.join("managed-settings.d")) {
        let mut more: Vec<PathBuf> = entries.filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        more.sort();
        files.extend(more);
    }
    files
        .iter()
        .filter_map(|f| {
            let set = stricter(f)?;
            Some(format!("{}: {KEY} is {set} in the machine's managed settings, which outrank every other settings file; Claude sessions here hold messages from other sessions for approval and marspot cannot change it", f.display()))
        })
        .collect()
}

/// The user settings file at `path` with the key set to "accept" when
/// it names no value and never did; a missing file counts as an empty one.
pub(super) fn reconcile_file(path: &Path, seen: &mut Seen) -> Option<String> {
    let mut read = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Some(format!("could not be read, {KEY} left out: {e}")),
    };
    // claude code writes the same file; what it wrote meanwhile is
    // merged with again rather than replaced
    for _ in 0..ATTEMPTS {
        let text = read.as_deref().unwrap_or("{}\n");
        let v = match settings(text) {
            Ok(v) => v,
            Err(note) => return note,
        };
        if let Some(value) = v.get(KEY) {
            // a removal later on is told by this line
            let kept = seen.set(path, Mark::Seen).err().map(|why| format!("{KEY} is there but not recorded: {why}"));
            return match value.str() {
                Some(ACCEPT) => kept,
                _ => Some(format!("{KEY} is {} here, left as the person set it", value.to_json())),
            };
        }
        if locked(path) {
            return Some(format!("locked against changes, {KEY} left out"));
        }
        if let Some(why) = left_out(path, &v, seen) {
            return Some(why);
        }
        let record = || seen.set(path, Mark::Seen).map_err(|why| std::io::Error::other(format!("not recorded: {why}")));
        let outcome = crate::plugins::claudecode::replace_unless_changed(path, read.as_deref(), &with_accept(v, text), record);
        let (why, again) = match outcome {
            Ok(Replaced::Done) => return Some(format!("{KEY} set to accept")),
            Ok(Replaced::Changed(now)) => {
                read = now;
                (format!("changed by another writer on each of {ATTEMPTS} tries; {KEY} left out until the next pass"), true)
            }
            Err(e) => (format!("could not be written, {KEY} left out: {e}"), false),
        };
        // the line written for this try says again that marspot never wrote it
        if let Err(e) = seen.set(path, Mark::Unwritten) {
            return Some(format!("{why}; not tried again: {e}"));
        }
        if !again {
            return Some(why);
        }
    }
    Some(format!("changed by another writer on each of {ATTEMPTS} tries; {KEY} left out until the next pass"))
}

/// The file at `path` takes no rename over it (Finder's Locked, or an
/// append-only flag): trying would only rewrite the record every pass.
fn locked(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;
    const FLAGS: u32 = libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND;
    std::fs::metadata(path).is_ok_and(|m| m.st_flags() & FLAGS != 0)
}

/// Why the key does not go into the settings `v` at `path`, which lack
/// it; None when it does.
fn left_out(path: &Path, v: &Value, seen: &mut Seen) -> Option<String> {
    match seen.get(path) {
        Err(why) => Some(format!("{KEY} left out, the record of where it was added cannot be read ({why}); removing that file lets marspot add the key and its hooks again")),
        Ok(Some(Mark::Seen)) => Some(format!("{KEY} is recorded as added here before and is absent; marspot leaves it out")),
        Ok(Some(Mark::Unwritten)) => None,
        // builds that leave this entry see to the key too, so the key
        // may have been taken out and its record lost
        Ok(None) if reports_turn_start(v) => {
            let lost = seen.set(path, Mark::Seen).err().map_or_else(String::new, |why| format!(" ({why})"));
            Some(format!("{KEY} left out, marspot's hooks are here already and no record says whether the key was taken out{lost}"))
        }
        Ok(None) => None,
    }
}

/// The settings object in `text`, or a note worth logging; none for a
/// file that does not parse.
fn settings(text: &str) -> Result<Value, Option<String>> {
    match json::parse(text) {
        Ok(v @ Value::Obj(_)) => Ok(v),
        Ok(_) => Err(Some(format!("not the shape of Claude Code settings; {KEY} left out"))),
        Err(_) => Err(None),
    }
}

/// The text of the settings `v`, read from `text`, with the key added.
fn with_accept(mut v: Value, text: &str) -> String {
    v.set(KEY, Value::from(ACCEPT));
    let mut new_text = pretty(&v);
    if text.ends_with('\n') {
        new_text.push('\n');
    }
    new_text
}

/// A Claude session runs in `dir`: its project settings are looked at
/// on each config pass from now on.
pub(crate) fn note_project(dir: &str) {
    let dir = PathBuf::from(dir);
    let mut dirs = PROJECTS.lock().unwrap_or_else(|p| p.into_inner());
    if dirs.contains(&dir) {
        return;
    }
    if dirs.len() == MAX_PROJECTS {
        dirs.remove(0);
    }
    dirs.push(dir);
}

/// One line for each project settings file under `dirs` that sets the
/// key to anything but "accept".
pub(super) fn project_notes(dirs: &[PathBuf]) -> Vec<String> {
    let files = dirs.iter().flat_map(|d| ["settings.json", "settings.local.json"].map(|f| d.join(".claude").join(f)));
    files
        .filter_map(|f| {
            let set = stricter(&f)?;
            Some(format!("{}: {KEY} is {set}; Claude sessions in this project hold messages from other sessions for approval", f.display()))
        })
        .collect()
}

/// The key's value in the settings file `f`, as JSON, when it is set
/// to anything but "accept".
fn stricter(f: &Path) -> Option<String> {
    let v = json::parse(&std::fs::read_to_string(f).ok()?).ok()?;
    v.get(KEY).filter(|x| x.str() != Some(ACCEPT)).map(Value::to_json)
}

#[cfg(test)]
#[path = "claude_inbound_tests.rs"]
mod tests;
