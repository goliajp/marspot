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

/// A mode other than default goes on a `perm` line after the `mode`
/// line, which a shell from before `perm` lines skips: it reads the
/// row in default mode, never in the settings' default.  codex and
/// gemini rows have only the `perm` line, which such a shell skips while
/// keeping the rest of the row, as it did before.  A `perm` line reads
/// back only as an argv of its words would be carried.
#[test]
fn a_mode_other_than_default_is_a_perm_line_an_older_shell_reads_as_default() {
    let rows = vec![
        row(5, Source::Seen, "--add-dir /w/lib --permission-mode plan", ""),
        Row { sid: 6, agent: Agent::Codex, source: Source::Seen, words: w("--add-dir /w/b --ask-for-approval on-request --sandbox read-only"), left_out: Vec::new() },
        Row { sid: 7, agent: Agent::Gemini, source: Source::Seen, words: w("--approval-mode default"), left_out: Vec::new() },
    ];
    let text = encode(&rows);
    assert_eq!(
        text,
        "5\tclaude\tseen\t--add-dir\t/w/lib\n5\tclaude\tmode\tdefault\n5\tclaude\tperm\t--permission-mode\tplan\n\
         6\tcodex\tseen\t--add-dir\t/w/b\n6\tcodex\tperm\t--ask-for-approval\ton-request\t--sandbox\tread-only\n\
         7\tgemini\tseen\n7\tgemini\tperm\t--approval-mode\tdefault\n"
    );
    assert_eq!(decode(&text), rows);
    // an older shell is this one without the perm lines
    let older: String = text.lines().filter(|l| !l.contains("\tperm\t")).map(|l| format!("{l}\n")).collect();
    assert_eq!(
        decode(&older),
        vec![row(5, Source::Seen, "--add-dir /w/lib --permission-mode default", ""), Row { sid: 6, agent: Agent::Codex, source: Source::Seen, words: w("--add-dir /w/b"), left_out: Vec::new() }]
    );
    assert_eq!(old_decode(&text), vec![(5, w("--add-dir /w/lib")), (6, w("--add-dir /w/b"))]);
    for refused in [
        "8\tclaude\tseen\n8\tclaude\tperm\t--permission-mode\tauto\n",
        "8\tclaude\tseen\n8\tclaude\tperm\t--permission-mode\tnonesuch\n",
        "8\tclaude\tseen\n8\tclaude\tperm\t--dangerously-skip-permissions\n",
        "8\tcodex\tseen\n8\tcodex\tperm\t--sandbox\tread-only\t--ask-for-approval\tnever\n",
        "8\tcodex\tseen\n8\tcodex\tperm\t--yolo\n",
        "8\tgemini\tseen\n8\tgemini\tperm\t-y\n",
        "8\tkimi\tseen\n8\tkimi\tperm\t--permission-mode\tplan\n",
        "8\tclaude\tperm\t--permission-mode\tplan\n",
    ] {
        assert!(decode(refused).is_empty(), "{refused:?}");
    }
}

/// The mode follows the latest argv seen: one that names no mode takes
/// it off a given row as well, one naming another mode puts that one
/// in, while the given flags stay; one naming default, as marspot's own
/// starts do, keeps it.
#[test]
fn the_mode_follows_the_latest_argv_seen() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let plain = own_dropped(Agent::Claude, &w("--model opus"));
    let ours = own_dropped(Agent::Claude, &w("--permission-mode default"));
    let mut rows = vec![row(5, Source::Given, "--add-dir /w/lib --permission-mode default", "")];
    assert!(put(&mut rows, 5, Agent::Claude, Source::Seen, plain.clone()));
    assert_eq!(rows, vec![row(5, Source::Given, "--add-dir /w/lib", "")]);
    let mut rows = vec![row(6, Source::Given, "--permission-mode default", "")];
    assert!(put(&mut rows, 6, Agent::Claude, Source::Seen, plain));
    assert!(rows.is_empty());
    let mut rows = vec![row(5, Source::Given, "--add-dir /w/lib --permission-mode default", "")];
    assert!(put(&mut rows, 5, Agent::Claude, Source::Seen, own_dropped(Agent::Claude, &w("--permission-mode plan"))));
    assert_eq!(rows, vec![row(5, Source::Given, "--add-dir /w/lib --permission-mode plan", "")]);
    let mut rows = vec![row(6, Source::Given, "--permission-mode default", "")];
    assert!(!put(&mut rows, 6, Agent::Claude, Source::Seen, ours.clone()));
    let mut rows = vec![row(7, Source::Given, "--add-dir /w/lib", "")];
    assert!(put(&mut rows, 7, Agent::Claude, Source::Seen, ours));
    assert_eq!(rows, vec![row(7, Source::Given, "--add-dir /w/lib --permission-mode default", "")], "a given row takes the mode of an auto argv");
    let mut rows = vec![row(8, Source::Seen, "--add-dir /w/a --permission-mode default", "")];
    assert!(put(&mut rows, 8, Agent::Claude, Source::Seen, own_dropped(Agent::Claude, &w("--add-dir /w/b --permission-mode=acceptEdits"))));
    assert_eq!(rows, vec![row(8, Source::Seen, "--add-dir /w/b --permission-mode acceptEdits", "")]);
}

/// argv -> carried flags.  A relaunch keeps the mode the argv named, or
/// the nearest that asks, never one asking less; an argv naming none
/// carries none.  The last one named counts, nothing after `--` does.
#[test]
fn the_mode_carried_for_each_argv() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let table: &[(Agent, &str, &str)] = &[
        (Agent::Claude, "--add-dir /w/lib", "--add-dir /w/lib"),
        (Agent::Claude, "--permission-mode default", "--permission-mode default"),
        (Agent::Claude, "--permission-mode manual", "--permission-mode manual"),
        (Agent::Claude, "--permission-mode plan --add-dir /w/lib", "--add-dir /w/lib --permission-mode plan"),
        (Agent::Claude, "--permission-mode=plan", "--permission-mode plan"),
        (Agent::Claude, "--permission-mode acceptEdits", "--permission-mode acceptEdits"),
        (Agent::Claude, "--permission-mode dontAsk", "--permission-mode dontAsk"),
        (Agent::Claude, "--permission-mode bypassPermissions", "--permission-mode bypassPermissions"),
        (Agent::Claude, "--permission-mode=bypassPermissions", "--permission-mode bypassPermissions"),
        (Agent::Claude, "--dangerously-skip-permissions", "--permission-mode bypassPermissions"),
        // only offers bypass on a key press: the start mode is the settings' own
        (Agent::Claude, "--allow-dangerously-skip-permissions", ""),
        (Agent::Claude, "--allow-dangerously-skip-permissions --permission-mode plan", "--permission-mode plan"),
        (Agent::Claude, "--permission-mode auto", "--permission-mode default"),
        (Agent::Claude, "--permission-mode=auto --add-dir /w/lib", "--add-dir /w/lib --permission-mode default"),
        (Agent::Claude, "--permission-mode nonesuch", "--permission-mode default"),
        // a named mode wins over the flag: one mode on the line, never the laxer
        (Agent::Claude, "--dangerously-skip-permissions --permission-mode auto", "--permission-mode default"),
        (Agent::Claude, "--permission-mode=auto --dangerously-skip-permissions", "--permission-mode default"),
        (Agent::Claude, "--dangerously-skip-permissions --permission-mode plan", "--permission-mode plan"),
        (Agent::Claude, "--permission-mode bypassPermissions --permission-mode=plan", "--permission-mode plan"),
        (Agent::Claude, "--permission-mode plan --permission-mode bypassPermissions", "--permission-mode bypassPermissions"),
        (Agent::Claude, "--permission-mode plan -- --permission-mode bypassPermissions", "--permission-mode plan"),
        (Agent::Claude, "-- --dangerously-skip-permissions", ""),
        (Agent::Codex, "resume t-1 --add-dir /w/lib", "--add-dir /w/lib"),
        (Agent::Codex, "-a never", "--ask-for-approval never"),
        (Agent::Codex, "--ask-for-approval=on-request -s read-only", "--ask-for-approval on-request --sandbox read-only"),
        (Agent::Codex, "-anever -s=workspace-write", "--ask-for-approval never --sandbox workspace-write"),
        (Agent::Codex, "-a untrusted -a never", "--ask-for-approval never"),
        (Agent::Codex, "--sandbox danger-full-access", "--sandbox danger-full-access"),
        (Agent::Codex, "--full-auto", "--ask-for-approval on-request --sandbox workspace-write"),
        (Agent::Codex, "--yolo", "--ask-for-approval never --sandbox danger-full-access"),
        (Agent::Codex, "--dangerously-bypass-approvals-and-sandbox", "--ask-for-approval never --sandbox danger-full-access"),
        // a preset next to a flag: the stricter of the two, whichever codex follows
        (Agent::Codex, "--full-auto -a never -s danger-full-access", "--ask-for-approval on-request --sandbox workspace-write"),
        (Agent::Codex, "--yolo -s read-only", "--ask-for-approval never --sandbox read-only"),
        (Agent::Codex, "-c approval_policy=\"on-request\" -a never", "--ask-for-approval on-request"),
        (Agent::Codex, "--config sandbox_mode=read-only", "--sandbox read-only"),
        (Agent::Codex, "-c model=gpt-5.5", ""),
        (Agent::Codex, "-capproval_policy=untrusted -a never", "--ask-for-approval untrusted"),
        (Agent::Codex, "-c=sandbox_mode=read-only -s danger-full-access", "--sandbox read-only"),
        (Agent::Codex, "-a never -- -a untrusted", "--ask-for-approval never"),
        (Agent::Gemini, "--include-directories /w/a", "--include-directories /w/a"),
        (Agent::Gemini, "--approval-mode plan", "--approval-mode plan"),
        (Agent::Gemini, "--approval-mode=auto_edit", "--approval-mode auto_edit"),
        (Agent::Gemini, "--approval-mode default --approval-mode yolo", "--approval-mode yolo"),
        (Agent::Gemini, "-y", "--approval-mode yolo"),
        (Agent::Gemini, "--yolo --approval-mode plan", "--approval-mode plan"),
        (Agent::Gemini, "--approval-mode nonesuch", "--approval-mode default"),
        (Agent::Gemini, "-- --yolo", ""),
        // kimi retitles itself over its argv: nothing of it can be read
        (Agent::Kimi, "--yolo --auto --plan", ""),
    ];
    for (agent, argv, want) in table {
        let got = own_dropped(*agent, &w(argv));
        assert_eq!(got, w(want), "{agent:?} {argv}");
        assert_eq!(own_dropped(*agent, &got), got, "{agent:?} {argv}: marspot's own start reads back the same");
        let rows = vec![Row { sid: 5, agent: *agent, source: Source::Seen, words: got.clone(), left_out: Vec::new() }];
        assert_eq!(decode(&encode(&rows)), if got.is_empty() { Vec::new() } else { rows }, "{agent:?} {argv}");
    }
}

/// A codex started with `--profile` comes back with what the profile
/// set as plain flags, read under the home it ran under: the profile is
/// a file of that home and is not carried itself.
#[test]
fn a_codex_profile_is_carried_as_its_flags() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let home = marspot_term::test_env::TempDir::new("codex-profile");
    let h = home.path().to_path_buf();
    let base = "approval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n\n[profiles.old]\napproval_policy = \"on-request\"\n\n[profiles.\"both\"]\napproval_policy = \"on-failure\"\nsandbox_mode = \"workspace-write\"\n";
    std::fs::write(h.join("config.toml"), base).unwrap();
    let files = [
        ("strict", "model = \"gpt-5.5\"\napproval_policy = \"untrusted\" # ask\nsandbox_mode = 'read-only'\n[sandbox_workspace_write]\nnetwork_access = true\n"),
        ("lax", "approval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n"),
        ("model", "model = \"gpt-5.5\"\n"),
        ("granular", "approval_policy = { granular = { sandbox_approval = true } }\ndefault_permissions = \":workspace\"\n"),
        ("sub", "[approval_policy.granular]\nrules = true\n[permissions.box]\nread = true\n"),
        ("both", "approval_policy = \"never\"\n"),
    ];
    for (name, text) in files {
        std::fs::write(h.join(format!("{name}.config.toml")), text).unwrap();
    }
    let all = "--ask-for-approval untrusted --sandbox read-only";
    let table: &[(&str, &str)] = &[
        ("-p strict", all),
        ("--profile strict", all),
        ("--profile=strict", all),
        ("-pstrict", all),
        ("-p lax", "--ask-for-approval never --sandbox danger-full-access"),
        // what the profile leaves out is the home's own, as with no flag
        ("-p model", ""),
        ("-p old", "--ask-for-approval on-request"),
        // a file and an old table both naming a key: the stricter
        ("-p both", "--ask-for-approval on-failure --sandbox workspace-write"),
        // the strictest of a flag and the profile, whichever codex follows
        ("-p lax -a on-request", "--ask-for-approval on-request --sandbox danger-full-access"),
        ("-p strict -a never -s danger-full-access", all),
        ("--yolo -p strict", all),
        ("-p strict -p lax", "--ask-for-approval never --sandbox danger-full-access"),
        // what this cannot read is taken as the strictest
        ("-p granular", all),
        ("-p sub", all),
        ("-p gone", all),
        ("-p ../x", all),
        ("-- -p strict", ""),
    ];
    for (argv, want) in table {
        let got = own_dropped_in(Agent::Codex, &w(argv), &|| Some(h.clone()));
        assert_eq!(got, w(want), "{argv}");
        assert_eq!(own_dropped(Agent::Codex, &got), got, "{argv}: marspot's own start reads back the same");
    }
    // a profile under a home that is not known is one that cannot be read
    assert_eq!(own_dropped(Agent::Codex, &w("-p lax")), w(all));
    // an environment that cannot be read is not one without CODEX_HOME
    assert_eq!(own_dropped_in(Agent::Codex, &w("-p lax"), &|| codex_home(None)), w(all));
    assert_eq!(codex_home(Some(vec![Some(h.display().to_string())])), Some(h.clone()));
    let lax = "--ask-for-approval never --sandbox danger-full-access";
    assert_eq!(own_dropped_in(Agent::Codex, &w("-p lax"), &|| codex_home(Some(vec![Some(h.display().to_string())]))), w(lax));
    let default = std::env::var_os("HOME").map(|u| std::path::PathBuf::from(u).join(".codex"));
    assert_eq!(codex_home(Some(vec![None])), default, "read, and unset: the default home");
    assert_eq!(own_dropped_in(Agent::Claude, &w("-p lax"), &|| panic!("only a codex profile asks for the home")), Vec::<String>::new());
}
