//! Claude Code's `crossSessionInbound` setting, kept at "accept" in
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
//! as it is.  A project's `settings.json` or `settings.local.json` in
//! its `.claude` directory may only tighten the user's value in
//! Claude Code, so one that sets anything but "accept" holds every
//! message in sessions started there; those files are reported, never
//! edited.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use marspot_peer::json::{self, Value};

use crate::plugins::claudecode::Replaced;

use super::claude_hooks::pretty;

pub(super) const KEY: &str = "crossSessionInbound";
const ACCEPT: &str = "accept";
/// Merges tried while another writer keeps changing the file.
const ATTEMPTS: usize = 3;

/// The working directories of the Claude sessions seen in panes, for
/// the project settings check; the oldest goes once the list is full.
static PROJECTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
const MAX_PROJECTS: usize = 256;

/// The user settings brought to "accept" where they name nothing, and
/// what the project settings of the sessions seen say.  Returns lines
/// worth logging.
pub(super) fn reconcile() -> Vec<String> {
    let mut notes = Vec::new();
    // a sandbox shares the developer's HOME, and these are the
    // developer's own settings
    if std::env::var_os("MARSPOT_DEV_SANDBOX").is_none() {
        for path in crate::plugins::claudecode::cc_settings_files() {
            if let Some(note) = reconcile_file(&path) {
                notes.push(format!("{}: {note}", path.display()));
            }
        }
    }
    let dirs = PROJECTS.lock().unwrap_or_else(|p| p.into_inner()).clone();
    notes.extend(project_notes(&dirs));
    notes
}

/// The user settings file at `path` with the key set to "accept" when
/// it names no value; a missing file counts as an empty one.
pub(super) fn reconcile_file(path: &Path) -> Option<String> {
    let mut read = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Some(format!("could not be read, {KEY} left out: {e}")),
    };
    // claude code writes the same file; what it wrote meanwhile is
    // merged with again rather than replaced
    for _ in 0..ATTEMPTS {
        let new_text = match with_accept(read.as_deref().unwrap_or("{}\n")) {
            Ok(text) => text,
            Err(note) => return note,
        };
        match crate::plugins::claudecode::replace_unless_changed(path, read.as_deref(), &new_text) {
            Ok(Replaced::Done) => return Some(format!("{KEY} set to accept")),
            Ok(Replaced::Changed(now)) => read = now,
            Err(e) => return Some(format!("could not be written, {KEY} left out: {e}")),
        }
    }
    Some(format!("changed by another writer on each of {ATTEMPTS} tries; {KEY} left out until the next pass"))
}

/// `text` with the key set to "accept", or why it is not written: a
/// note worth logging, or none when there is nothing to do.
fn with_accept(text: &str) -> Result<String, Option<String>> {
    let mut v = json::parse(text).map_err(|_| None)?;
    if !matches!(v, Value::Obj(_)) {
        return Err(Some(format!("not the shape of Claude Code settings; {KEY} left out")));
    }
    match v.get(KEY) {
        Some(Value::Str(s)) if s == ACCEPT => return Err(None),
        Some(other) => return Err(Some(format!("{KEY} is {} here, left as the person set it", other.to_json()))),
        None => v.set(KEY, Value::from(ACCEPT)),
    }
    let mut new_text = pretty(&v);
    if text.ends_with('\n') {
        new_text.push('\n');
    }
    Ok(new_text)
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
            let v = json::parse(&std::fs::read_to_string(&f).ok()?).ok()?;
            let set = v.get(KEY).filter(|x| x.str() != Some(ACCEPT))?;
            Some(format!("{}: {KEY} is {}; Claude sessions in this project hold messages from other sessions for approval", f.display(), set.to_json()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-inbound-{}", marspot_peer::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_key_is_added_beside_everything_else_once() {
        let d = dir();
        let f = d.join("settings.json");
        let before = "{\n  \"model\": \"opus\",\n  \"env\": {\n    \"A\": \"1\"\n  },\n  \"hooks\": {}\n}\n";
        std::fs::write(&f, before).unwrap();
        assert_eq!(reconcile_file(&f).as_deref(), Some("crossSessionInbound set to accept"));
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(text, "{\n  \"model\": \"opus\",\n  \"env\": {\n    \"A\": \"1\"\n  },\n  \"hooks\": {},\n  \"crossSessionInbound\": \"accept\"\n}\n");
        let modified = std::fs::metadata(&f).unwrap().modified().unwrap();
        assert_eq!(reconcile_file(&f), None, "already accept: not written again");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), text);
        assert_eq!(std::fs::metadata(&f).unwrap().modified().unwrap(), modified);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_value_the_person_set_is_left_alone() {
        let d = dir();
        let f = d.join("settings.json");
        for set in ["{\"crossSessionInbound\": \"hold\"}", "{\"crossSessionInbound\": \"refuse\"}\n", "{\"crossSessionInbound\": 1}", "[1]", "{ \"model\": "] {
            std::fs::write(&f, set).unwrap();
            let note = reconcile_file(&f);
            assert_eq!(std::fs::read_to_string(&f).unwrap(), set);
            if set.starts_with("{\"cross") {
                assert!(note.as_deref().is_some_and(|n| n.contains("left as the person set it")), "{note:?}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The profiles' files are links to one shared file: it is written
    /// through the link, which stays a link.
    #[test]
    fn a_profile_link_is_written_through() {
        let d = dir();
        let shared = d.join("shared.json");
        std::fs::write(&shared, "{\n  \"model\": \"opus\"\n}\n").unwrap();
        let profile = d.join("profile-1");
        std::fs::create_dir_all(&profile).unwrap();
        let link = profile.join("settings.json");
        std::os::unix::fs::symlink(&shared, &link).unwrap();
        let real = link.canonicalize().unwrap();
        assert_eq!(reconcile_file(&real).as_deref(), Some("crossSessionInbound set to accept"));
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        let v = json::parse(&std::fs::read_to_string(&link).unwrap()).unwrap();
        assert_eq!((v.str_at("model"), v.str_at(KEY)), (Some("opus"), Some("accept")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The note is logged with the file's path in front of it.
    #[test]
    fn a_file_that_cannot_be_written_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir();
        let f = d.join("settings.json");
        std::fs::write(&f, "{}\n").unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o500)).unwrap();
        let note = reconcile_file(&f);
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(note.as_deref().is_some_and(|n| n.starts_with("could not be written, crossSessionInbound left out: ") && n.contains("ermission denied")), "{note:?}");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_missing_file_is_started_with_the_key() {
        let d = dir();
        let f = d.join("settings.json");
        assert_eq!(reconcile_file(&f).as_deref(), Some("crossSessionInbound set to accept"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\n  \"crossSessionInbound\": \"accept\"\n}\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_stricter_project_is_reported_and_not_edited() {
        let d = dir();
        let (strict, lenient, plain) = (d.join("strict"), d.join("lenient"), d.join("plain"));
        for p in [&strict, &lenient, &plain] {
            std::fs::create_dir_all(p.join(".claude")).unwrap();
        }
        std::fs::write(strict.join(".claude").join("settings.local.json"), "{\"crossSessionInbound\": \"refuse\"}").unwrap();
        std::fs::write(lenient.join(".claude").join("settings.json"), "{\"crossSessionInbound\": \"accept\"}").unwrap();
        std::fs::write(plain.join(".claude").join("settings.json"), "{\"model\": \"opus\"}").unwrap();
        let notes = project_notes(&[strict.clone(), lenient, plain]);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with(&strict.join(".claude").join("settings.local.json").display().to_string()) && notes[0].contains("\"refuse\""), "{notes:?}");
        assert_eq!(std::fs::read_to_string(strict.join(".claude").join("settings.local.json")).unwrap(), "{\"crossSessionInbound\": \"refuse\"}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
