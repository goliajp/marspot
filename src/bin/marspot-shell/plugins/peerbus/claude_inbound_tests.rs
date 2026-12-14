use super::*;
use super::super::claude_inbound_seen::Mark;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("pb-inbound-{}", marspot_peer::rand::hex(6)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The record of this test's files, read afresh as a restart would.
fn record(d: &Path) -> Seen {
    Seen::load(&d.join("seen.tsv"))
}

/// What is in `d` beside the record.
fn left_in(d: &Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n != "seen.tsv").collect()
}

#[test]
fn the_key_is_added_beside_everything_else_once() {
    let d = dir();
    let f = d.join("settings.json");
    let before = "{\n  \"model\": \"opus\",\n  \"env\": {\n    \"A\": \"1\"\n  },\n  \"hooks\": {}\n}\n";
    std::fs::write(&f, before).unwrap();
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some("crossSessionInbound set to accept"));
    let text = std::fs::read_to_string(&f).unwrap();
    assert_eq!(text, "{\n  \"model\": \"opus\",\n  \"env\": {\n    \"A\": \"1\"\n  },\n  \"hooks\": {},\n  \"crossSessionInbound\": \"accept\"\n}\n");
    let modified = std::fs::metadata(&f).unwrap().modified().unwrap();
    assert_eq!(reconcile_file(&f, &mut record(&d)), None, "already accept: not written again");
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
        let note = reconcile_file(&f, &mut record(&d));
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
    assert_eq!(reconcile_file(&real, &mut record(&d)).as_deref(), Some("crossSessionInbound set to accept"));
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
    let kept = Writable(dir());
    std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(0o500)).unwrap();
    let note = reconcile_file(&f, &mut record(&kept.0));
    assert_eq!(record(&kept.0).get(&f), Ok(Some(Mark::Unwritten)), "tried again on the next pass");
    let written = || std::fs::metadata(kept.0.join("seen.tsv")).unwrap().modified().unwrap();
    let before = written();
    reconcile_file(&f, &mut record(&kept.0));
    assert_eq!(written(), before, "a file that stays unwritable rewrites no record");
    let left = std::fs::read_to_string(&f);
    drop(d);
    assert!(note.as_deref().is_some_and(|n| n.starts_with("could not be written, crossSessionInbound left out: ") && n.contains("ermission denied")), "{note:?}");
    assert_eq!(left.unwrap(), "{}\n");
}

const ADDED: &str = "crossSessionInbound set to accept";
const TAKEN_OUT: &str = "crossSessionInbound is recorded as added here before and is absent; marspot leaves it out";
/// A settings file with the hook that only builds seeing to the key leave.
const HOOKED: &str = "{\n  \"hooks\": {\n    \"UserPromptSubmit\": [\n      {\n        \"hooks\": [\n          {\n            \"type\": \"command\",\n            \"command\": \"/b/marspot-peer claude-hook\"\n          }\n        ]\n      }\n    ]\n  }\n}\n";

#[test]
fn a_key_taken_out_again_stays_out_and_a_new_profile_still_gets_it() {
    let d = dir();
    let f = d.join("settings.json");
    std::fs::write(&f, "{}\n").unwrap();
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(ADDED));
    // rewritten through a new inode, as claude code does, without the key
    for text in ["{\n  \"model\": \"opus\"\n}\n", HOOKED, "{}"] {
        let tmp = d.join("other");
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(&tmp, &f).unwrap();
        for _ in 0..2 {
            assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(TAKEN_OUT));
        }
        assert_eq!(std::fs::read_to_string(&f).unwrap(), text);
    }
    std::fs::remove_file(&f).unwrap();
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(TAKEN_OUT));
    assert!(!f.exists());

    let new = d.join("profile-2.json");
    assert_eq!(reconcile_file(&new, &mut record(&d)).as_deref(), Some(ADDED));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_value_that_was_there_before_marspot_looked_is_not_added_once_gone() {
    for set in ["{\"crossSessionInbound\": \"accept\"}\n", "{\"crossSessionInbound\": \"hold\"}\n"] {
        let d = dir();
        let f = d.join("settings.json");
        std::fs::write(&f, set).unwrap();
        reconcile_file(&f, &mut record(&d));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), set);
        std::fs::write(&f, "{}\n").unwrap();
        assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(TAKEN_OUT));
        std::fs::remove_dir_all(&d).unwrap();
    }
}

#[test]
fn nothing_is_added_where_a_removal_cannot_be_ruled_out() {
    let d = dir();
    let f = d.join("settings.json");
    // no record, and an earlier pass was in the file
    std::fs::write(&f, HOOKED).unwrap();
    assert!(reconcile_file(&f, &mut record(&d)).is_some_and(|n| n.contains("no record says")));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), HOOKED);
    // a damaged record, whatever the file
    std::fs::write(d.join("seen.tsv"), "damaged").unwrap();
    std::fs::write(&f, "{}\n").unwrap();
    assert!(reconcile_file(&f, &mut record(&d)).is_some_and(|n| n.contains("cannot be read")));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}\n");
    std::fs::remove_dir_all(&d).unwrap();
}

/// Without its line on disk the key is not written, and the file is not
/// settled for hooks: put in now they would pass for a removal once the
/// record works.
#[test]
fn a_key_that_cannot_be_recorded_is_not_written_and_keeps_the_hooks_out() {
    let d = dir();
    let f = d.join("settings.json");
    std::fs::write(&f, "{}\n").unwrap();
    // the record's temp file cannot be made
    let blocked = d.join("seen.tsv.new");
    std::fs::create_dir(&blocked).unwrap();
    let mut seen = record(&d);
    assert!(reconcile_file(&f, &mut seen).is_some_and(|n| n.contains("not recorded")));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}\n");
    assert!(!settled(&f, Some(&seen)));
    std::fs::remove_dir(&blocked).unwrap();
    let mut seen = record(&d);
    assert_eq!(reconcile_file(&f, &mut seen).as_deref(), Some(ADDED));
    assert!(settled(&f, Some(&seen)));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A locked file is left alone without touching the record.
#[test]
fn a_locked_file_rewrites_no_record() {
    let d = dir();
    let f = d.join("settings.json");
    std::fs::write(&f, "{}\n").unwrap();
    std::fs::write(d.join("seen.tsv"), "# marspot claude-inbound 1\n").unwrap();
    let c = std::ffi::CString::new(f.to_str().unwrap()).unwrap();
    // SAFETY: a nul-terminated path that lives through the call
    assert_eq!(unsafe { libc::chflags(c.as_ptr(), libc::UF_IMMUTABLE as _) }, 0);
    let note = reconcile_file(&f, &mut record(&d));
    let line = record(&d).get(&f);
    // SAFETY: as above
    assert_eq!(unsafe { libc::chflags(c.as_ptr(), 0) }, 0);
    assert_eq!(note.as_deref(), Some("locked against changes, crossSessionInbound left out"));
    assert_eq!(line, Ok(None));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}\n");
    // a value already there is recorded all the same: the record is elsewhere
    std::fs::write(&f, "{\"crossSessionInbound\": \"accept\"}\n").unwrap();
    // SAFETY: as above
    assert_eq!(unsafe { libc::chflags(c.as_ptr(), libc::UF_IMMUTABLE as _) }, 0);
    let note = reconcile_file(&f, &mut record(&d));
    let line = record(&d).get(&f);
    // SAFETY: as above
    assert_eq!(unsafe { libc::chflags(c.as_ptr(), 0) }, 0);
    assert_eq!((note, line), (None, Ok(Some(Mark::Seen))));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A damaged record settles only what shows marspot was there; once it
/// is removed the key and the hooks come.
#[test]
fn a_damaged_record_keeps_new_files_unsettled_until_it_is_removed() {
    let d = dir();
    let (f, hooked) = (d.join("settings.json"), d.join("hooked.json"));
    std::fs::write(&f, "{}\n").unwrap();
    std::fs::write(&hooked, HOOKED).unwrap();
    std::fs::write(d.join("seen.tsv"), "damaged").unwrap();
    let mut seen = record(&d);
    assert!(reconcile_file(&f, &mut seen).is_some_and(|n| n.contains("removing that file")));
    assert!(!settled(&f, Some(&seen)) && settled(&hooked, Some(&seen)) && !settled(&f, None));
    std::fs::remove_file(d.join("seen.tsv")).unwrap();
    let mut seen = record(&d);
    assert_eq!(reconcile_file(&f, &mut seen).as_deref(), Some(ADDED));
    assert!(settled(&f, Some(&seen)));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A profile removed and made again under its old name is a new one.
#[test]
fn a_line_whose_directory_went_goes_with_it() {
    let d = dir();
    let profile = d.join("profile-3");
    std::fs::create_dir(&profile).unwrap();
    let f = profile.join("settings.json");
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(ADDED));
    std::fs::remove_dir_all(&profile).unwrap();
    assert_eq!(record(&d).get(&f), Ok(None));
    std::fs::create_dir(&profile).unwrap();
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(ADDED));
    std::fs::remove_dir_all(&d).unwrap();
}

/// The hooks' writer does not put back a key taken out while it worked.
#[test]
fn the_hooks_do_not_write_over_a_change_made_meanwhile() {
    let d = dir();
    let f = d.join("settings.json");
    std::fs::write(&f, "{\n  \"crossSessionInbound\": \"accept\"\n}\n").unwrap();
    let hook = BeforeRename::set(|p| std::fs::write(p, "{}\n").unwrap());
    let note = crate::plugins::peerbus::claude_hooks::reconcile_file(&f, "/b/marspot-peer claude-hook");
    drop(hook);
    assert_eq!(note.as_deref(), Some("changed meanwhile, hooks left for the next pass"));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_file_another_writer_kept_changing_is_tried_again_although_the_hooks_went_in() {
    let d = dir();
    let f = d.join("settings.json");
    std::fs::write(&f, "{}\n").unwrap();
    let hook = BeforeRename::set(|p| {
        let n = std::fs::read_to_string(p).unwrap().len();
        std::fs::write(p, format!("{{}}{}", " ".repeat(n))).unwrap();
    });
    reconcile_file(&f, &mut record(&d));
    drop(hook);
    std::fs::write(&f, HOOKED).unwrap();
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some(ADDED));
    std::fs::remove_dir_all(&d).unwrap();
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
    let note = reconcile_file(&f, &mut record(&d));
    drop(hook);
    assert_eq!(note.as_deref(), Some("crossSessionInbound set to accept"));
    assert_eq!(tries.get(), 2, "one try lost to the other writer, the second one taken");
    let text = std::fs::read_to_string(&f).unwrap();
    assert_eq!(text, "{\n  \"model\": \"opus\",\n  \"theme\": \"dark\",\n  \"crossSessionInbound\": \"accept\"\n}\n");
    let left = left_in(&d);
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
    let note = reconcile_file(&f, &mut record(&d));
    drop(hook);
    assert_eq!(note.as_deref(), Some("changed by another writer on each of 3 tries; crossSessionInbound left out until the next pass"));
    assert_eq!(tries.get(), ATTEMPTS);
    assert_eq!(record(&d).get(&f), Ok(Some(Mark::Unwritten)), "the next pass tries again");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\"n\": 3}\n", "what the other writer wrote last");
    let left = left_in(&d);
    assert_eq!(left, [std::ffi::OsString::from("settings.json")], "no temp file is left behind");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_missing_file_is_started_with_the_key() {
    let d = dir();
    let f = d.join("settings.json");
    assert_eq!(reconcile_file(&f, &mut record(&d)).as_deref(), Some("crossSessionInbound set to accept"));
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
