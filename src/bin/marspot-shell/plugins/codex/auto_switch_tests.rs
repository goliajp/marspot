use super::*;
use marspot_term::test_env::TempDir;

const FREE: Checks = Checks { thread: true, argv: true, switching: false, cool_down: false, told: false, locks: true, peer: Peer::Free };
const W: Want = Want { sid: 487, from: 2, to: 1, why: "out", refused_at: None };

#[test]
fn codex_auto_switch_refuses_for_each_reason_and_says_which() {
    // (checks, decision): a local refusal wins over whatever peerbus said
    let table: [(Checks, Option<Result<(), &str>>); 13] = [
        (FREE, Some(Ok(()))),
        (Checks { switching: true, cool_down: true, ..FREE }, Some(Err("switching"))),
        (Checks { cool_down: true, told: true, ..FREE }, Some(Err("cool_down"))),
        (Checks { told: true, argv: false, ..FREE }, Some(Err("stop_paying_told"))),
        (Checks { argv: false, thread: false, ..FREE }, Some(Err("custom_command"))),
        (Checks { thread: false, locks: false, ..FREE }, Some(Err("thread_unknown"))),
        (Checks { locks: false, peer: Peer::Held("busy"), ..FREE }, Some(Err("locks_not_shared"))),
        (Checks { peer: Peer::Held("busy"), ..FREE }, Some(Err("busy"))),
        (Checks { peer: Peer::Held("sub_agent"), ..FREE }, Some(Err("sub_agent"))),
        (Checks { peer: Peer::Held("queued"), ..FREE }, Some(Err("queued"))),
        (Checks { peer: Peer::Held("state_unknown"), ..FREE }, Some(Err("state_unknown"))),
        // the local checks passed and peerbus is still to be asked
        (Checks { peer: Peer::Unasked, ..FREE }, None),
        (Checks { locks: false, peer: Peer::Unasked, ..FREE }, Some(Err("locks_not_shared"))),
    ];
    for (c, want) in table {
        assert_eq!(decide(&c), want, "{c:?}");
    }
}

#[test]
fn codex_auto_switch_records_replay_to_the_same_decision() {
    let checks = [
        FREE,
        Checks { switching: true, ..FREE },
        Checks { cool_down: true, ..FREE },
        Checks { told: true, peer: Peer::Unasked, ..FREE },
        Checks { argv: false, peer: Peer::Unasked, ..FREE },
        Checks { thread: false, peer: Peer::Unasked, ..FREE },
        Checks { locks: false, peer: Peer::Unasked, ..FREE },
        Checks { peer: Peer::Held("busy"), ..FREE },
        Checks { peer: Peer::Held("sub_agent"), ..FREE },
        Checks { peer: Peer::Held("queued"), ..FREE },
        Checks { peer: Peer::Held("not_bound"), ..FREE },
        Checks { peer: Peer::Held("switching"), ..FREE },
    ];
    let mut n = 0;
    for (i, c) in checks.iter().enumerate() {
        let mode = if i % 2 == 0 { "dryrun" } else { "live" };
        let line = record(&W, mode, c, decide(c).unwrap());
        assert!(line.starts_with(&format!("to=P1 why=out mode={mode} ")), "{line}");
        let (written, again) = replay(&line).expect("a record reads back");
        assert_eq!(written, again, "{line}");
        n += 1;
    }
    assert!(n >= 10, "ten records at least");
    let line = record(&W, "dryrun", &FREE, Ok(()));
    assert_eq!(line, "to=P1 why=out mode=dryrun thread=1 argv=1 switching=0 cool_down=0 told=0 locks=1 held=- decision=switch");
    // a record whose checks were changed reads back to another decision
    let (written, again) = replay(&line.replace("held=-", "held=queued")).unwrap();
    assert_eq!((written.as_str(), again.as_str()), ("switch", "held:queued"));
    assert_eq!(replay("to=P1 why=out held=maybe decision=switch"), None, "not a record");
}

#[test]
fn codex_auto_switch_reads_the_locks_shared_only_through_one_directory() {
    let t = TempDir::new("codex-locks-shared");
    let shared = t.path().join(".codex-shared/thread-writer-locks");
    std::fs::create_dir_all(&shared).unwrap();
    let home = |n: u8| t.path().join(format!(".codex-profile-{n}"));
    for n in 1..=4 {
        std::fs::create_dir_all(home(n)).unwrap();
    }
    for n in [1, 2] {
        std::os::unix::fs::symlink(&shared, home(n).join("thread-writer-locks")).unwrap();
    }
    std::fs::create_dir_all(home(3).join("thread-writer-locks")).unwrap();
    assert!(locks_shared(&home(1), &home(2)));
    assert!(!locks_shared(&home(1), &home(1)), "one home is no move");
    assert!(!locks_shared(&home(1), &home(3)), "a directory of its own");
    assert!(!locks_shared(&home(1), &home(4)), "no lock directory read");
}
