//! Acceptance 9: a host with two idle sessions; over 60 seconds the
//! library's own threads never run, while other sessions of the same
//! account write the directories the hosted ones live in.  A thread that wakes, for anything,
//! is charged CPU time, so its user and system time, as the kernel
//! keeps them per thread, must not move.  The same reading must move
//! when the sessions are given work, or it proves nothing.

mod support;

use std::time::Duration;

use support::Sandbox;

const PROC_PIDTHREADINFO: i32 = 5;
const PROC_PIDLISTTHREADS: i32 = 6;

#[repr(C)]
struct ThreadInfo {
    user_ns: u64,
    system_ns: u64,
    cpu_usage: i32,
    policy: i32,
    run_state: i32,
    flags: i32,
    sleep_time: i32,
    curpri: i32,
    priority: i32,
    maxpriority: i32,
    name: [u8; 64],
}

unsafe extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut std::ffi::c_void, size: i32) -> i32;
}

/// CPU nanoseconds of each thread of `pid` whose name starts `embed-`.
fn embed_threads(pid: i32) -> Vec<(String, u64)> {
    let mut ids = [0u64; 256];
    // SAFETY: the buffer holds 256 thread handles, as passed.
    let n = unsafe { proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, ids.as_mut_ptr().cast(), (ids.len() * 8) as i32) };
    assert!(n > 0, "the host's threads can be listed");
    let mut out = Vec::new();
    for &t in &ids[..n as usize / 8] {
        // SAFETY: zero is a valid value of every field.
        let mut info: ThreadInfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<ThreadInfo>() as i32;
        // SAFETY: the buffer is one ThreadInfo, as passed.
        if unsafe { proc_pidinfo(pid, PROC_PIDTHREADINFO, t, (&raw mut info).cast(), size) } != size {
            continue;
        }
        let end = info.name.iter().position(|&b| b == 0).unwrap_or(64);
        let name = String::from_utf8_lossy(&info.name[..end]).into_owned();
        if name.starts_with("embed-") {
            out.push((name, info.user_ns + info.system_ns));
        }
    }
    out.sort();
    out
}

#[test]
fn embed_idle_sessions_cost_the_library_no_wakeup_in_a_minute() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let mark = h.mark();
    let ids = [h.start(&sb, "w1"), h.start(&sb, "w2")];
    for id in ids {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    // a turn each, so each has its transcript and record and watches
    // the directories it shares with other sessions no more
    for (n, id) in ids.iter().enumerate() {
        assert!(h.cmd(&format!("say {id} next w{n} warm")).starts_with("ok say"));
        h.wait_line(20, |l| l.contains(&format!("state: AwaitingInput, tag: Some(\"w{n}\")")));
    }
    // what the starts set in motion settles
    std::thread::sleep(Duration::from_secs(5));
    let before = embed_threads(h.pid());
    let names: Vec<&str> = before.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["embed-control", "embed-inbox", "embed-slow", "embed-watch"], "every thread is found by name");
    // other sessions of the account, and of the same directory, come
    // and go meanwhile: none of it is the host's business
    let account = sb.dir.join("home/.claude-profile-1");
    let project = std::fs::read_dir(account.join("projects")).unwrap().flatten().next().unwrap().path();
    for n in 0..6 {
        std::thread::sleep(Duration::from_secs(10));
        for dir in [account.join("sessions"), project.clone()] {
            let f = dir.join(format!("other-{n}.json"));
            std::fs::write(&f, "{}").unwrap();
            std::fs::remove_file(&f).unwrap();
        }
    }
    let after = embed_threads(h.pid());
    assert_eq!(after, before, "no thread of the library ran in 60 s of idle");

    // the control: work for a session is seen by the watch thread
    h.cmd(&format!("say {} next t1 wake", ids[0]));
    h.wait_line(20, |l| l.contains("state: AwaitingInput, tag: Some(\"t1\")"));
    let woke = embed_threads(h.pid());
    assert!(woke[3].1 > before[3].1, "the watch thread's time moves when it works: {before:?} {woke:?}");
}
