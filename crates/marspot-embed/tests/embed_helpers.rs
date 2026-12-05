//! Acceptance 5: helpers write their results and the host gets each in
//! a `HelperEnded`, byte for byte as the file holds it; a helper under a
//! session ends when that session does.

mod support;

use support::Sandbox;

/// The `result: Some("…")` of an event line, unescaped as `Debug` wrote it.
fn result_of(line: &str) -> String {
    let start = line.find("result: Some(\"").expect("a result") + "result: Some(\"".len();
    let rest = &line[start..];
    let end = rest.find("\"), last_screen").expect("the end of the result");
    rest[..end].replace("\\n", "\n").replace("\\\"", "\"").replace("\\\\", "\\")
}

/// Text with its spaces gone: a line wraps at the terminal's width, and
/// a space that falls on a row's end is trimmed with the row.
fn flat(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The rows helper `id`'s session process last published.
fn screen(sb: &Sandbox, id: u64) -> String {
    let regions = marspot_term::grid_shm::SessionRegions::in_root(&sb.state(), id);
    let Ok(Some(f)) = marspot_term::grid_shm::peek_frame(&regions) else { return String::new() };
    let cols = usize::from(f.cols.max(1));
    let rows = f.cells.chunks(cols).map(|r| r.iter().map(|c| if c.ch == '\0' { ' ' } else { c.ch }).collect::<String>());
    rows.map(|r| r.trim_end().to_string()).collect::<Vec<_>>().join("\n")
}

fn helper(h: &mut support::Host, parent: &str, sb: &Sandbox, tag: &str, task: &str) -> u64 {
    let a = h.cmd(&format!("helper {parent} {} {tag} {task}", sb.work().display()));
    a.strip_prefix("ok helper ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap()
}

#[test]
fn embed_two_helpers_end_with_their_results_and_a_parent_ends_its_helper() {
    let mut sb = Sandbox::new();
    let slow = sb.dir.join("slow-start");
    sb.extra_env.push(("FAKE_EMBED_SLOW_START".into(), slow.to_string_lossy().into_owned()));
    let mut h = sb.host();
    let parent = h.start(&sb, "w1");
    h.wait_state(parent, "AwaitingInput", 20);
    let mark = h.mark();
    let a = helper(&mut h, "host", &sb, "ta", "first task");
    let b = helper(&mut h, &parent.to_string(), &sb, "tb", "second task");
    for (id, tag, task) in [(a, "ta", "first task"), (b, "tb", "second task")] {
        let ended = h.wait_from(mark, 30, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id}), why: Done")));
        assert!(ended.contains(&format!("tag: Some(\"{tag}\")")), "{ended}");
        let file = std::fs::read_to_string(sb.state().join(format!("helpers/{id}/result.md"))).unwrap();
        assert_eq!(file, format!("result of: {task}"));
        assert_eq!(result_of(&ended), file, "the event carries the file as it is");
    }
    assert_eq!(h.cmd("helpers").trim_end(), "ok helpers", "ended helpers are not listed");

    std::fs::write(sb.hold(), "").unwrap();
    // its agent comes up late, as on a loaded machine: the shell has
    // taken the launch line well before
    std::fs::write(&slow, "").unwrap();
    let c = helper(&mut h, &parent.to_string(), &sb, "tc", "held task");
    h.wait_line(20, |l| l.contains(&format!("HelperState {{ h: HelperId({c}), state: Working")));
    let task = format!("helpers/{c}/task.md");
    assert!(sb.logged("turn").iter().any(|l| l.contains(&task)), "working means its agent's turn has begun: {:?}", sb.logged("start"));
    // the screen is published by the session process on its own, after
    // the agent printed: wait for it there, not for a while
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !flat(&screen(&sb, c)).contains("workingon:Readthetaskin") {
        assert!(std::time::Instant::now() < deadline, "the agent's line never reached the screen: {}", screen(&sb, c));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let pid = sb.l3_pid(c);
    assert!(h.cmd(&format!("end {parent}")).starts_with("ok end"));
    let ended = h.wait_line(20, |l| l.contains(&format!("HelperEnded {{ h: HelperId({c}), why: ParentEnded")));
    assert!(
        ended.contains("last_screen: \"") && flat(&ended.replace("\\n", "")).contains("workingon:Readthetaskin"),
        "the last screen shows the helper's agent: {ended}"
    );
    assert!(!support::alive(pid), "the helper's process ended with its parent");
    std::fs::remove_file(sb.hold()).unwrap();
}

/// Acceptance 8, last part: an agent in a hosted session starts a helper
/// with `marspot-peer helper start`; it reaches the host's own socket,
/// hangs under that session and ends with its result as an event.
#[test]
fn embed_a_helper_an_agent_starts_belongs_to_its_host_and_session() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let parent = h.start(&sb, "w1");
    h.wait_state(parent, "AwaitingInput", 20);
    assert!(h.cmd(&format!("say {parent} next t1 FAKE-HELPER")).starts_with("ok say"));
    let ended = h.wait_line(40, |l| l.contains("HelperEnded {") && l.contains("why: Done"));
    assert!(ended.contains("result: Some(\"result of: sub task\")"), "{ended}");
    let peer = sb.logged("peer");
    assert_eq!(peer.len(), 1, "{peer:?}");
    assert!(peer[0].contains(&format!("started {}.h", support::HOST)), "{peer:?}");
    let id: u64 = ended.split("HelperId(").nth(1).unwrap().split(')').next().unwrap().parse().unwrap();
    assert!(!sb.state().join(format!("embed/sessions/{id}.json")).exists(), "an ended helper leaves no record");
    let task = std::fs::read_to_string(sb.state().join(format!("helpers/{id}/task.md"))).unwrap();
    assert_eq!(task, "sub task");
}
