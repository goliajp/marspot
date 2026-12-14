//! Writing the settings file: whole, or the one line of the credits
//! choice.

use std::io::{self, Write};
use std::path::Path;

use super::values::split_kv;
use super::{SchedCredits, Settings, path, render};

/// Write `s` over the file, keeping what `render` keeps of it.
pub fn write(s: &Settings) -> io::Result<()> {
    let p = path();
    let existing = std::fs::read_to_string(&p).unwrap_or_default();
    replace(&p, &render(s, &existing))
}

/// Record `choice` as made by the person, changing only the file's
/// `sched.credits` line, or appending one where it has none.  A file that
/// is there and cannot be read is left alone.
pub fn write_credits(choice: SchedCredits) -> io::Result<()> {
    let p = path();
    let existing = match std::fs::read_to_string(&p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        read => read?,
    };
    replace(&p, &with_credits(&existing, choice))
}

/// `existing` with `choice` on its credits line: the last of several, as
/// that is the one read.
pub(super) fn with_credits(existing: &str, choice: SchedCredits) -> String {
    let new = format!("sched.credits = {}", choice.as_str());
    let mut at = 0;
    let mut line = None;
    for l in existing.split_inclusive('\n') {
        let body = l.trim_end_matches(['\n', '\r']);
        if split_kv(body).is_some_and(|(k, _)| k == "sched.credits") {
            line = Some(at..at + body.len());
        }
        at += l.len();
    }
    match line {
        Some(r) => format!("{}{new}{}", &existing[..r.start], &existing[r.end..]),
        None if existing.is_empty() || existing.ends_with('\n') => format!("{existing}{new}\n"),
        None => format!("{existing}\n{new}\n"),
    }
}

/// Atomic write — `.tmp` + rename, as every other state file does.
fn replace(p: &Path, body: &str) -> io::Result<()> {
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut tmp = p.to_path_buf();
    tmp.set_extension("toml.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, p)
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;

    const FILE: &str = "# mine\r\n  reclaim.enabled=off\nsched.credits = last\n\nsched.min_stay_h = 2\nnext.key = \"x\"";

    #[test]
    fn a_credits_choice_changes_only_its_line() {
        for (choice, word) in [(SchedCredits::Last, "last-chosen"), (SchedCredits::Hold, "hold"), (SchedCredits::Free, "free")] {
            let out = with_credits(FILE, choice);
            assert_eq!(out, FILE.replace("sched.credits = last", &format!("sched.credits = {word}")));
            assert_eq!(parse(&out).sched.credits, choice);
        }
        let crlf = "sched.credits = last\r\na = 1\r\n";
        assert_eq!(with_credits(crlf, SchedCredits::Last), "sched.credits = last-chosen\r\na = 1\r\n");
        let twice = "sched.credits = hold\nsched.credits = last\n";
        assert_eq!(with_credits(twice, SchedCredits::Last), "sched.credits = hold\nsched.credits = last-chosen\n", "the line that is read");
    }

    #[test]
    fn a_credits_choice_is_appended_where_the_file_has_no_line() {
        assert_eq!(with_credits("", SchedCredits::Last), "sched.credits = last-chosen\n");
        assert_eq!(with_credits("a = 1\n", SchedCredits::Last), "a = 1\nsched.credits = last-chosen\n");
        assert_eq!(with_credits("# sched.credits = hold", SchedCredits::Free), "# sched.credits = hold\nsched.credits = free\n");
    }

    #[test]
    fn a_credits_choice_is_written_to_the_file_and_no_other_write_touches_it() {
        let dir = crate::test_env::TempDir::new("settings-credits");
        let mut env = crate::test_env::EnvGuard::new();
        env.set("MARSPOT_STATE_DIR", dir.path());
        std::fs::write(path(), FILE).unwrap();
        write_credits(SchedCredits::Last).unwrap();
        assert_eq!(std::fs::read_to_string(path()).unwrap(), with_credits(FILE, SchedCredits::Last));
        assert!(!dir.join("settings.toml.tmp").exists());
        // another setting written from settings read before the choice
        write(&Settings { reclaim_enabled: true, ..parse(FILE) }).unwrap();
        let after = parse(&std::fs::read_to_string(path()).unwrap());
        assert_eq!((after.sched.credits, after.reclaim_enabled), (SchedCredits::Last, true));
        // a file that is not text is not replaced
        std::fs::write(path(), [0xff, 0xfe]).unwrap();
        assert!(write_credits(SchedCredits::Last).is_err());
        assert_eq!(std::fs::read(path()).unwrap(), [0xff, 0xfe]);
        // none yet
        std::fs::remove_file(path()).unwrap();
        write_credits(SchedCredits::Hold).unwrap();
        assert_eq!(std::fs::read_to_string(path()).unwrap(), "sched.credits = hold\n");
    }
}
