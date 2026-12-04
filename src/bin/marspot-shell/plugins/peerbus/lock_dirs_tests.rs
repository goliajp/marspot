use super::super::claude_hooks::HOOKS;
use super::*;
use marspot_term::test_env::TempDir;

/// The last hooks written into lock directories.
const LAST: &[(&str, &str)] = PAST_HOOKS[2];

/// A home with the lock directory of account 3, and what a build that
/// took it for an account's directory left in it.
struct Bench {
    home: TempDir,
    lock: PathBuf,
}

const OLD: Duration = Duration::from_secs(3600);

fn skill_text(skill: &str, name: &str) -> Vec<u8> {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("assets/skills");
    fs::read(root.join(skill).join(name)).unwrap()
}

fn settings(hooks: &[(&str, &str)], status: bool) -> String {
    let mut v = obj([]);
    if status {
        let command = claudecode::hook_command(Path::new("/h/Application Support/marspot-shell"), "");
        v.set("statusLine", obj([("type", Value::from("command")), ("command", Value::from(command.as_str()))]));
    }
    if !hooks.is_empty() {
        with_hooks(&mut v, hooks, &command_of(Path::new("/h/.local/bin/marspot-peer")));
    }
    format!("{}\n", pretty(&v))
}

impl Bench {
    fn new() -> Bench {
        let home = TempDir::new("lock-dirs");
        let lock = home.join(".claude-profile-3.lock");
        fs::create_dir_all(home.join(".claude-profile-3")).unwrap();
        for (skill, name) in [("marspot-profiles", "SKILL.md"), ("marspot-profiles", "profiles.sh"), ("marspot-panes", "SKILL.md"), ("marspot-helpers", "SKILL.md")] {
            let dir = lock.join("skills").join(skill);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(name), skill_text(skill, name)).unwrap();
        }
        fs::write(lock.join("settings.json"), settings(LAST, true)).unwrap();
        let b = Bench { home, lock };
        b.touched(SystemTime::now() - OLD);
        b
    }

    fn touched(&self, at: SystemTime) {
        File::open(&self.lock).unwrap().set_times(FileTimes::new().set_modified(at)).unwrap();
    }

    fn mtime(&self) -> SystemTime {
        fs::metadata(&self.lock).unwrap().modified().unwrap()
    }

    fn entries(&self) -> usize {
        fn count(d: &Path) -> usize {
            fs::read_dir(d).unwrap().map(|e| e.unwrap()).map(|e| if e.file_type().unwrap().is_dir() { 1 + count(&e.path()) } else { 1 }).sum()
        }
        count(&self.lock)
    }

    fn look(&self, s: &mut Sweep) -> Vec<String> {
        s.look(self.home.path(), SystemTime::now())
    }
}

#[test]
fn lock_dirs_are_emptied_of_what_marspot_wrote_and_kept() {
    let b = Bench::new();
    let before = b.mtime();
    let mut s = Sweep::default();
    let notes = b.look(&mut s);
    assert!(notes.len() == 1 && notes[0].contains("5 files"), "{notes:?}");
    assert_eq!(b.entries(), 0);
    assert!(b.lock.is_dir(), "the directory is Claude Code's");
    assert_eq!(b.mtime(), before, "it does not read as held because of us");
    // again, in this run and in the next one
    for s in [&mut s, &mut Sweep::default()] {
        assert!(b.look(s).is_empty());
        assert_eq!((b.entries(), b.mtime()), (0, before));
    }
    assert!(fs::remove_dir(&b.lock).is_ok(), "and what Claude Code does next works");
}

#[test]
fn lock_dirs_held_are_not_touched_until_they_are_let_go() {
    let b = Bench::new();
    let all = b.entries();
    let mut s = Sweep::default();
    // renewed just now; renewed a minute ago, which Claude Code takes
    // for abandoned; and ahead of the clock, as taking a lock leaves it
    for at in [SystemTime::now(), SystemTime::now() - Duration::from_secs(70), SystemTime::now() + Duration::from_secs(1)] {
        b.touched(at);
        let before = b.mtime();
        assert!(b.look(&mut s).is_empty());
        assert_eq!((b.entries(), b.mtime()), (all, before));
    }
    b.touched(SystemTime::now() - OLD);
    assert_eq!(b.look(&mut s).len(), 1);
    assert_eq!(b.entries(), 0);
}

#[test]
fn lock_dirs_held_at_every_look_are_given_up() {
    let b = Bench::new();
    let mut s = Sweep::default();
    b.touched(SystemTime::now() + OLD);
    for _ in 0..LOOKS {
        assert!(b.look(&mut s).is_empty());
    }
    b.touched(SystemTime::now() - OLD);
    assert!(b.look(&mut s).is_empty());
    assert!(b.entries() > 0);
}

/// Anything not ours stops the clean-up of that directory, and of no other.
#[test]
fn lock_dirs_with_one_foreign_entry_keep_everything() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 10] = [
        ("a file", |l| fs::write(l.join("owner"), "1").unwrap()),
        ("a directory", |l| fs::create_dir(l.join("sessions")).unwrap()),
        ("a key in the settings", |l| fs::write(l.join("settings.json"), settings(LAST, true).replacen('{', "{\n  \"model\": \"opus\",", 1)).unwrap()),
        ("a status line of someone's chained", |l| fs::write(l.join("settings.json"), settings(LAST, true).replace("--cc-statusline", "--cc-statusline --chain 'mine'")).unwrap()),
        ("other programs", |l| fs::write(l.join("settings.json"), settings(LAST, true).replace("marspot-peer", "other-peer")).unwrap()),
        ("no settings at all", |l| fs::write(l.join("settings.json"), "").unwrap()),
        ("a link", |l| {
            fs::rename(l.join("settings.json"), l.with_extension("moved")).unwrap();
            std::os::unix::fs::symlink(l.with_extension("moved"), l.join("settings.json")).unwrap();
        }),
        ("an edited skill", |l| fs::write(l.join("skills/marspot-panes/SKILL.md"), "mine\n").unwrap()),
        ("a file beside a skill's", |l| fs::write(l.join("skills/marspot-panes/notes.md"), "").unwrap()),
        ("another skill", |l| fs::create_dir(l.join("skills/mine")).unwrap()),
    ];
    for (what, change) in changes {
        let b = Bench::new();
        change(&b.lock);
        b.touched(SystemTime::now() - OLD);
        let (all, before) = (b.entries(), b.mtime());
        let clean = b.home.join(".claude-profile-4.lock");
        fs::create_dir(&clean).unwrap();
        fs::write(clean.join("settings.json"), settings(LAST, false)).unwrap();
        File::open(&clean).unwrap().set_times(FileTimes::new().set_modified(before)).unwrap();
        let mut s = Sweep::default();
        let notes = b.look(&mut s);
        assert_eq!(notes.len(), 2, "{what}: {notes:?}");
        assert!(notes[0].contains("not marspot's"), "{what}: {notes:?}");
        assert_eq!((b.entries(), b.mtime()), (all, before), "{what}");
        assert_eq!(fs::read_dir(&clean).unwrap().count(), 0, "{what}");
        assert!(b.look(&mut s).is_empty(), "{what}: said once");
    }
}

#[test]
fn lock_dirs_settings_are_known_in_every_form_marspot_wrote() {
    for hooks in PAST_HOOKS.into_iter().chain([&[][..]]) {
        for status in [true, false] {
            let text = settings(hooks, status);
            assert!(is_our_settings(text.as_bytes()), "{text}");
            assert!(!is_our_settings(text.trim_end().as_bytes()), "{text}");
        }
    }
}

/// The past's hooks are written out, whatever `HOOKS` is today.
#[test]
fn lock_dirs_know_the_three_past_sets_of_hooks() {
    let entry = |tool: &str| {
        let matcher = if tool.is_empty() { String::new() } else { format!("        \"matcher\": \"{tool}\",\n") };
        format!("      {{\n{matcher}        \"hooks\": [\n          {{\n            \"type\": \"command\",\n            \"command\": \"'/h/marspot-peer' claude-hook\"\n          }}\n        ]\n      }}")
    };
    let text = |events: &[(&str, &str)]| {
        let events: Vec<String> = events.iter().map(|(event, tool)| format!("    \"{event}\": [\n{}\n    ]", entry(tool))).collect();
        format!("{{\n  \"hooks\": {{\n{}\n  }}\n}}\n", events.join(",\n"))
    };
    let (pre, stop) = (("PreToolUse", "SendMessage"), ("Stop", ""));
    for events in [&[pre, ("PostToolUse", "ListAgents")][..], &[pre, ("PostToolUse", "ListAgents"), stop], &[pre, ("PostToolUse", "ListAgents|SendMessage"), stop]] {
        assert!(is_our_settings(text(events).as_bytes()), "{}", text(events));
    }
    assert!(!is_our_settings(text(&[pre, ("PostToolUse", "ListAgents|Later"), stop]).as_bytes()));
}

/// The form really written: by the code that writes it, into a
/// directory with no settings, hooks and status line in either order.
#[test]
fn lock_dirs_settings_are_what_the_writers_write() {
    let d = TempDir::new("lock-dirs-written");
    let peer = command_of(Path::new("/h/.local/bin/marspot-peer"));
    let shell = Path::new("/h/Application Support/marspot/marspot-shell");
    for hooks_first in [true, false] {
        let f = d.join(format!("{hooks_first}.json"));
        let hooks = || super::super::claude_hooks::reconcile_file(&f, &peer);
        let status = || claudecode::reconcile_statusline_in(true, Some(shell), std::slice::from_ref(&f));
        // what is written today, which is not the past's once HOOKS changes
        let ours = || is_settings_with(&fs::read(&f).unwrap(), &[HOOKS]);
        if hooks_first {
            hooks();
            assert!(ours());
            status();
        } else {
            status();
            assert!(ours());
            hooks();
        }
        let text = fs::read_to_string(&f).unwrap();
        assert!(ours() && text.contains("--cc-statusline") && text.contains("claude-hook"), "{text}");
    }
}

#[test]
fn lock_dirs_are_only_those_of_numbered_claude_accounts() {
    let h = TempDir::new("lock-dirs-names");
    for name in [".claude-profile-2.lock", ".claude-profile-11.lock", ".claude-profile-2", ".claude-profile-x.lock", ".claude-profile-.lock", ".claude.lock", ".codex-profile-2.lock"] {
        fs::create_dir(h.join(name)).unwrap();
    }
    fs::write(h.join(".claude-profile-4.lock"), "").unwrap();
    std::os::unix::fs::symlink(h.join(".claude-profile-2"), h.join(".claude-profile-5.lock")).unwrap();
    assert_eq!(lock_dirs(h.path()), [h.join(".claude-profile-11.lock"), h.join(".claude-profile-2.lock")]);
}
