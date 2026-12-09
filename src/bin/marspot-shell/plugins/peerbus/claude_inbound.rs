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
//! edited.  The machine's managed settings outrank every other file;
//! one that sets anything but "accept" is reported the same way and
//! never written.  So is a configuration profile installed by device
//! management for Claude Code's preferences domain, which outranks the
//! managed settings files.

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
    notes.extend(managed_notes(Path::new(MANAGED_DIR)));
    let user = std::env::var("USER").ok();
    notes.extend(profile_notes(Path::new(MANAGED_PREFS_DIR), user.as_deref()));
    notes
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
    let out = match std::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-", "--"]).arg(f).stdin(std::process::Stdio::null()).output() {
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

    /// Makes the directory writable again and removes it, also when the
    /// test panics before its end.
    struct Writable(PathBuf);

    impl Drop for Writable {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The note is logged with the file's path in front of it.
    #[test]
    fn a_file_that_cannot_be_written_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let d = Writable(dir());
        let f = d.0.join("settings.json");
        std::fs::write(&f, "{}\n").unwrap();
        std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(0o500)).unwrap();
        let note = reconcile_file(&f);
        let left = std::fs::read_to_string(&f);
        drop(d);
        assert!(note.as_deref().is_some_and(|n| n.starts_with("could not be written, crossSessionInbound left out: ") && n.contains("ermission denied")), "{note:?}");
        assert_eq!(left.unwrap(), "{}\n");
    }

    /// `change` runs where another writer could change the file: after
    /// the temp file is written, before the check that precedes the
    /// rename.  Cleared again when the test ends, panic or not.
    struct BeforeRename;

    impl BeforeRename {
        fn set(change: impl FnMut(&Path) + 'static) -> BeforeRename {
            crate::plugins::claudecode::BEFORE_RENAME.with(|h| *h.borrow_mut() = Some(Box::new(change)));
            BeforeRename
        }
    }

    impl Drop for BeforeRename {
        fn drop(&mut self) {
            crate::plugins::claudecode::BEFORE_RENAME.with(|h| *h.borrow_mut() = None);
        }
    }

    #[test]
    fn a_write_by_another_writer_is_merged_with_on_the_next_try() {
        let d = dir();
        let f = d.join("settings.json");
        std::fs::write(&f, "{\n  \"model\": \"opus\"\n}\n").unwrap();
        let tries = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = tries.clone();
        let hook = BeforeRename::set(move |p| {
            seen.set(seen.get() + 1);
            if seen.get() == 1 {
                std::fs::write(p, "{\n  \"model\": \"opus\",\n  \"theme\": \"dark\"\n}\n").unwrap();
            }
        });
        let note = reconcile_file(&f);
        drop(hook);
        assert_eq!(note.as_deref(), Some("crossSessionInbound set to accept"));
        assert_eq!(tries.get(), 2, "one try lost to the other writer, the second one taken");
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(text, "{\n  \"model\": \"opus\",\n  \"theme\": \"dark\",\n  \"crossSessionInbound\": \"accept\"\n}\n");
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("settings.json")], "no temp file is left behind");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_changed_on_every_try_is_left_alone_with_a_note() {
        let d = dir();
        let f = d.join("settings.json");
        std::fs::write(&f, "{}\n").unwrap();
        let tries = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = tries.clone();
        let hook = BeforeRename::set(move |p| {
            seen.set(seen.get() + 1);
            std::fs::write(p, format!("{{\"n\": {}}}\n", seen.get())).unwrap();
        });
        let note = reconcile_file(&f);
        drop(hook);
        assert_eq!(note.as_deref(), Some("changed by another writer on each of 3 tries; crossSessionInbound left out until the next pass"));
        assert_eq!(tries.get(), ATTEMPTS);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\"n\": 3}\n", "what the other writer wrote last");
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("settings.json")], "no temp file is left behind");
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
    fn a_stricter_managed_policy_is_reported_and_not_edited() {
        let d = dir();
        assert!(managed_notes(&d).is_empty(), "no managed settings here");
        let main = d.join("managed-settings.json");
        std::fs::write(&main, "{\"crossSessionInbound\": \"hold\"}").unwrap();
        let drop_ins = d.join("managed-settings.d");
        std::fs::create_dir_all(&drop_ins).unwrap();
        std::fs::write(drop_ins.join("20-open.json"), "{\"crossSessionInbound\": \"accept\"}").unwrap();
        std::fs::write(drop_ins.join("10-shut.json"), "{\"crossSessionInbound\": \"refuse\"}").unwrap();
        std::fs::write(drop_ins.join("notes.txt"), "{\"crossSessionInbound\": \"refuse\"}").unwrap();
        let notes = managed_notes(&d);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].starts_with(&main.display().to_string()) && notes[0].contains("\"hold\" in the machine's managed settings"), "{notes:?}");
        assert!(notes[1].starts_with(&drop_ins.join("10-shut.json").display().to_string()) && notes[1].contains("\"refuse\""), "{notes:?}");
        assert_eq!(std::fs::read_to_string(&main).unwrap(), "{\"crossSessionInbound\": \"hold\"}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// `json` written as a plist of the binary form a profile installs.
    fn binary_plist(f: &Path, json: &str) {
        let src = f.with_extension("json");
        std::fs::write(&src, json).unwrap();
        let st = std::process::Command::new("/usr/bin/plutil").args(["-convert", "binary1", "-o"]).arg(f).arg(&src).status().unwrap();
        assert!(st.success());
        std::fs::remove_file(&src).unwrap();
    }

    #[test]
    fn a_stricter_configuration_profile_is_reported_and_not_edited() {
        let d = dir();
        assert!(profile_notes(&d, Some("me")).is_empty(), "no profile here");
        let machine = d.join("com.anthropic.claudecode.plist");
        binary_plist(&machine, r#"{"crossSessionInbound": "refuse", "permissions": {"deny": ["SendMessage"]}}"#);
        std::fs::create_dir_all(d.join("me")).unwrap();
        let mine = d.join("me").join("com.anthropic.claudecode.plist");
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>crossSessionInbound</key><string>hold</string></dict></plist>\n";
        std::fs::write(&mine, xml).unwrap();
        std::fs::create_dir_all(d.join("other")).unwrap();
        binary_plist(&d.join("other").join("com.anthropic.claudecode.plist"), r#"{"crossSessionInbound": "refuse"}"#);
        let before = std::fs::read(&machine).unwrap();
        let notes = profile_notes(&d, Some("me"));
        assert_eq!(notes.len(), 2, "the machine's and this user's, not another user's: {notes:?}");
        assert!(notes[0].starts_with(&machine.display().to_string()) && notes[0].contains("\"refuse\" in a configuration profile"), "{notes:?}");
        assert!(notes[1].starts_with(&mine.display().to_string()) && notes[1].contains("\"hold\""), "{notes:?}");
        assert_eq!(std::fs::read(&machine).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), xml);
        for user in [None, Some(""), Some(".."), Some("me/..")] {
            assert_eq!(profile_notes(&d, user).len(), 1, "{user:?}: the machine's only");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_profile_naming_accept_or_nothing_says_nothing() {
        let d = dir();
        let f = d.join("com.anthropic.claudecode.plist");
        for json in [r#"{"crossSessionInbound": "accept"}"#, r#"{"permissions": {"deny": ["Bash"]}}"#] {
            binary_plist(&f, json);
            assert!(profile_notes(&d, None).is_empty(), "{json}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A managed plist that cannot be read as an object is reported rather
    /// than taken as no value.
    #[test]
    fn a_profile_that_is_not_an_object_or_too_large_is_reported() {
        let d = dir();
        let f = d.join("com.anthropic.claudecode.plist");
        let cases: [(&[u8], &str); 3] = [(b"not a plist", "plutil: "), (b"[\"accept\"]", "not an object"), (&[b' '; (MAX_PROFILE_BYTES + 1) as usize], "more than 1048576")];
        for (bytes, why) in cases {
            if bytes.starts_with(b"[") {
                binary_plist(&f, std::str::from_utf8(bytes).unwrap());
            } else {
                std::fs::write(&f, bytes).unwrap();
            }
            let notes = profile_notes(&d, None);
            assert_eq!(notes.len(), 1, "{why}");
            assert!(notes[0].contains("cannot be read (") && notes[0].contains(why), "{notes:?}");
        }
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir_all(&f).unwrap();
        assert!(profile_notes(&d, None)[0].contains("not a file"));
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
