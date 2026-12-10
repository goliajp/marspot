//! How the carried mode is kept: on a line of its own in
//! `pane-flags.tsv`, and following the latest argv seen in the pane.

use marspot_peer::control::AgentKind;

use super::super::{Row, Source, allow, decode, encode, put};
use super::*;

fn w(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

fn row(sid: u64, source: Source, words: &str, left: &str) -> Row {
    Row { sid, agent: Agent::Claude, source, words: w(words), left_out: w(left) }
}

/// What a shell from before `mode` lines reads: rows whose words are
/// all listed flags, and nothing of a line of another kind.
fn old_decode(text: &str) -> Vec<(u64, Vec<String>)> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let words: Vec<String> = f[3..].iter().map(|s| s.to_string()).collect();
        if matches!(f[2], "given" | "seen") && !words.is_empty() && allow::carried(AgentKind::Claude, &words) == words {
            rows.push((f[0].parse().unwrap(), words));
        }
    }
    rows
}

/// The mode goes on a line of its own after its row, which a shell from
/// before it skips while keeping the rest of the row; this shell reads
/// the row back whole, a row with nothing but the mode too.
#[test]
fn the_mode_is_a_line_of_its_own_that_an_older_shell_skips() {
    let rows = vec![
        row(5, Source::Seen, "--add-dir /w/lib --system-prompt-file /p/s.md --permission-mode default", "--system-prompt-file /p/s.md"),
        row(6, Source::Given, "--permission-mode default", ""),
        row(7, Source::Given, "--add-dir /w/b", ""),
    ];
    let text = encode(&rows);
    assert_eq!(
        text,
        "5\tclaude\tseen\t--add-dir\t/w/lib\t--system-prompt-file\t/p/s.md\n5\tclaude\tleft\t--system-prompt-file\t/p/s.md\n5\tclaude\tmode\tdefault\n\
         6\tclaude\tgiven\n6\tclaude\tmode\tdefault\n7\tclaude\tgiven\t--add-dir\t/w/b\n"
    );
    assert_eq!(decode(&text), rows);
    assert_eq!(old_decode(&text), vec![(5, w("--add-dir /w/lib --system-prompt-file /p/s.md")), (7, w("--add-dir /w/b"))]);
    for refused in ["8\tclaude\tseen\n8\tclaude\tmode\tauto\n", "8\tcodex\tseen\n8\tcodex\tmode\tdefault\n", "8\tclaude\tmode\tdefault\n", "8\tclaude\tseen\t--permission-mode\tdefault\n"] {
        assert!(decode(refused).is_empty(), "{refused:?}");
    }
}

/// The mode follows the latest argv seen: one that names no mode, or
/// one marspot does not carry, takes it off a given row as well, while
/// the given flags stay; one naming default, as marspot's own starts
/// do, keeps it.
#[test]
fn the_mode_follows_the_latest_argv_seen() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let bypass = own_dropped(Agent::Claude, &w("--permission-mode bypassPermissions"));
    let plain = own_dropped(Agent::Claude, &w("--model opus"));
    let ours = own_dropped(Agent::Claude, &w("--permission-mode default"));
    for seen in [&bypass, &plain] {
        let mut rows = vec![row(5, Source::Given, "--add-dir /w/lib --permission-mode default", "")];
        assert!(put(&mut rows, 5, Agent::Claude, Source::Seen, seen.clone()));
        assert_eq!(rows, vec![row(5, Source::Given, "--add-dir /w/lib", "")], "{seen:?}");
        let mut rows = vec![row(6, Source::Given, "--permission-mode default", "")];
        assert!(put(&mut rows, 6, Agent::Claude, Source::Seen, seen.clone()));
        assert!(rows.is_empty(), "{seen:?}");
    }
    let mut rows = vec![row(6, Source::Given, "--permission-mode default", "")];
    assert!(!put(&mut rows, 6, Agent::Claude, Source::Seen, ours.clone()));
    let mut rows = vec![row(7, Source::Given, "--add-dir /w/lib", "")];
    assert!(put(&mut rows, 7, Agent::Claude, Source::Seen, ours));
    assert_eq!(rows, vec![row(7, Source::Given, "--add-dir /w/lib --permission-mode default", "")], "a given row takes the mode of an auto argv");
    let mut rows = vec![row(8, Source::Seen, "--add-dir /w/a --permission-mode default", "")];
    assert!(put(&mut rows, 8, Agent::Claude, Source::Seen, own_dropped(Agent::Claude, &w("--add-dir /w/b --permission-mode=acceptEdits"))));
    assert_eq!(rows, vec![row(8, Source::Seen, "--add-dir /w/b", "")]);
}
