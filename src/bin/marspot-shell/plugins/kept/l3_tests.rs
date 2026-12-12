//! A kept pane against real session processes and the codex stand-in:
//! its session process ends and its directory is deleted, the keeper
//! tries to open it again, the pane the core opens in its place is bound
//! to its row, and the kept agent is started in it on its account, its
//! model and in its directory, logged as `launch.marspot reason=keep_open`.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use marspot_term::kept_panes;
use marspot_term::test_env::EnvGuard;

use super::*;
use crate::plugins::codex::standin_support_tests::{build_standin, codex_in, now, shell_of, Daemon};
use crate::plugins::l3_support_tests::{spawn_l3, until, OpsHost, Proxy, Root};

#[test]
fn a_kept_pane_whose_session_is_gone_comes_back_running_its_agent() {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: needs real session processes — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return;
    }
    let root = Root(PathBuf::from(format!("/tmp/mskp-{}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    let (bin, home, state, work) = (root.0.join("bin"), root.0.join("home"), root.0.join("state"), root.0.join("work"));
    let account = home.join(".codex-profile-2");
    for d in [&bin, &account, &state, &work] {
        fs::create_dir_all(d).unwrap();
    }
    crate::plugins::usage::login_read::signed_in::fixture::log_in(crate::plugins::handoff::Agent::Codex, &account, "two");
    let _daemon = Daemon::of(&account, &root.0);
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", &state).set("HOME", &home);
    crate::test_log::open();
    build_standin(&bin.join("codex"));
    let shell = marspot_term::test_env::shell_without_rc_files(&root.0, "/bin/zsh");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let base = u64::from(std::process::id()) * 100_000;
    let (gone_sid, new_sid) = (base + 11, base + 12);
    let plugin_state = state.join("plugins/kept");

    // the kept pane, then its shell quits and its session directory goes
    let first = spawn_l3(gone_sid, &shell, &path, &[]);
    until("the kept pane's shell", || shell_of(gone_sid));
    let work_s = work.display().to_string();
    let row = Kept { name: Some("cfo".into()), cwd: work_s.clone(), agent: "codex".into(), profile: Some(2), model: Some("gpt-5.5".into()), sid: Some(gone_sid), extra: Default::default() };
    kept_panes::keep(row).unwrap();
    let extra = vec!["--add-dir".to_string(), work_s.clone()];
    crate::plugins::handoff::launch_flags::give(gone_sid, crate::plugins::handoff::Agent::Codex, extra);
    drop(first);
    fs::remove_dir_all(marspot_term::session_registry::session_dir(gone_sid)).unwrap();

    // the core opens the pane the keeper asks for; here it is opened by hand
    let second = spawn_l3(new_sid, &shell, &path, &[]);
    until("the new pane's shell", || shell_of(new_sid));
    let host = OpsHost::new(plugin_state, Arc::new(Proxy::of(&second)));
    let mut p = KeptPlugin { pace: Pace::own(), ..KeptPlugin::new() };
    p.opener = Arc::new(move |k: &Kept| {
        assert_eq!((k.cwd.as_str(), k.name.as_deref()), (work_s.as_str(), Some("cfo")), "opened in its directory under its name");
        Ok(new_sid)
    });
    p.init(&host).unwrap();
    let look = |p: &mut KeptPlugin| {
        p.io.as_ref().unwrap().settle();
        p.look(&host, &now());
        host.drive();
    };
    look(&mut p);
    assert!(p.gone.contains_key(&Ident::Sid(gone_sid)), "seen gone, opened once the grace is over");
    p.gone.insert(Ident::Sid(gone_sid), Instant::now() - OPEN_GRACE * 2);
    let started = until("codex to be started in the new pane", || {
        look(&mut p);
        codex_in(new_sid)
    });
    assert_eq!(kept_panes::read()[0].sid, Some(new_sid), "the row follows the pane");
    let argv = until("the stand-in's command line", || crate::plugins::pidtree::proc_cmdline(started.pid));
    assert!(argv.contains(&format!("codex -m gpt-5.5 --add-dir {}", work.display())), "the gone pane's flags: {argv}");
    let codex_home = marspot_proc::proc_env_value(started.pid, "CODEX_HOME");
    assert_eq!(codex_home.as_deref(), Some(account.to_str().unwrap()), "on its account");
    let cwd = crate::plugins::pidtree::proc_cwd(started.pid).map(|c| fs::canonicalize(c).unwrap());
    assert_eq!(cwd, Some(fs::canonicalize(&work).unwrap()), "in its directory");
    let log = until("the launch line", || {
        host.drive();
        let t = crate::test_log::text();
        t.lines().any(|l| l.contains("launch.marspot") && l.contains("reason=keep_open")).then_some(t)
    });
    let launch = log.lines().find(|l| l.contains("launch.marspot")).unwrap();
    for want in [format!("sid={new_sid}"), "agent=codex".into(), "account=P2".into()] {
        assert!(launch.contains(&want), "{want} missing: {launch}");
    }

    // running, it is left alone: no second start
    for _ in 0..3 {
        p.pace.set_last_start(None);
        look(&mut p);
    }
    assert_eq!(host.sent.lock().unwrap().len(), 1, "one start per pane");
    assert!(state::marks().is_empty(), "its agent runs: no mark");

    unsafe { libc::kill(started.pid, libc::SIGTERM) };
    until("the started codex to be gone", || codex_in(new_sid).is_none().then_some(()));
    drop(second);
}
