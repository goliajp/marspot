//! The codex process behind a pane: which profile directory it runs
//! under, and how to move it to another one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use marspot_term::agent::AgentKind;

use super::looks_like_codex;
use crate::plugins::{pidtree, pty_op};

/// The thread a codex process was started to resume, from its argv
/// (`codex resume <uuid>`).  None for a fresh one, or `--last`.
pub(crate) fn argv_thread_id(codex_pid: i32) -> Option<String> {
    let line = pidtree::proc_cmdline(codex_pid)?;
    let mut it = line.split(' ');
    it.by_ref().find(|w| *w == "resume")?;
    it.find(|w| !w.starts_with('-')).filter(|w| is_thread_id(w)).map(str::to_string)
}

/// Shaped like a thread id: a uuid.
pub(super) fn is_thread_id(w: &str) -> bool {
    w.len() == 36 && w.chars().filter(|c| *c == '-').count() == 4
}

/// The home a live codex runs under: its `CODEX_HOME`, or `~/.codex`.
pub(crate) fn home_of(codex_pid: i32) -> Option<PathBuf> {
    home_from(marspot_proc::proc_env_value(codex_pid, "CODEX_HOME"))
}

/// [`home_of`] from the process's `CODEX_HOME`, already read.
pub(crate) fn home_from(codex_home: Option<String>) -> Option<PathBuf> {
    codex_home
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
}

/// The reasoning efforts codex accepts.
///
/// Read out of the binary rather than assumed: its serde variant table
/// carries `low`/`medium`/`high` adjacently, and the only `minimal` in
/// there belongs to filesystem paths.
/// Account profiles, the `CODEX_HOME` kind.
///
/// Not `codex -p <name>`, which layers a named set of CONFIG values
/// (`$CODEX_HOME/<name>.config.toml`).  This is the other axis: a
/// whole directory with its own login, history and config, selected by
/// pointing `CODEX_HOME` at it — the exact analogue of
/// `CLAUDE_CONFIG_DIR`, which the claudecode plugin next door has
/// cycled for a year.
///
/// `~/.codex` itself is the default, and on this machine it is a
/// SYMLINK to `.codex-profile-1`; a link is followed so the default and
/// the profile it points at are not offered as two separate things
/// that do the same.
///
/// Every numbered directory there is, by number.
pub(crate) fn profile_dirs() -> Vec<(u8, std::path::PathBuf)> {
    std::env::var_os("HOME").map(|h| AgentKind::Codex.profile_dirs(std::path::Path::new(&h))).unwrap_or_default()
}

/// The profile a live codex belongs to, read off the process rather
/// than reconstructed.
///
/// `CODEX_HOME` is what the `codexN` shell aliases set, and reading it
/// back is the alias's own expansion made explicit — reproducing the
/// alias would depend on the user's rc file still defining it, in that
/// shell, at that moment.  Unset means the default `~/.codex`, which
/// is resolved through symlinks so a link to `.codex-profile-1` reads
/// as profile 1 and not as a nameless "default".
///
/// Takes the process's `CODEX_HOME`, already read.
pub(super) fn profile_from(codex_home: Option<String>) -> Option<u8> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    let raw = codex_home
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let real = std::fs::canonicalize(&raw).unwrap_or(raw);
    AgentKind::Codex.profile_of(&real)
}

/// What the pane is running, remembered so a menu pick knows what it
/// is changing and what to leave alone.
#[derive(Clone)]
pub(crate) struct PaneCodex {
    /// The pane.
    pub sid: u64,
    /// From an observation up to two seconds old; the switch's
    /// terminate step re-checks it when it acts.
    pub codex: pidtree::ProcId,
    pub shell_pid: i32,
    /// Which `CODEX_HOME` this pane's codex is running under, read off
    /// the live process.  `None` when it could not be determined —
    /// the menu then marks nothing as current rather than guessing.
    pub profile: Option<u8>,
    /// Its command line, when it could be read.
    pub argv: Option<Vec<String>>,
}

/// Take codex down and bring the SAME thread back under another
/// account profile, in the directory it ran in.
///
/// `CODEX_HOME` on the resume line rather than the `codexN` alias: an
/// alias is an interactive shell's, defined in the user's rc file, and
/// reproducing one depends on all of that still being true in that
/// shell at that moment.  Setting the variable IS what the alias
/// expands to.  The thread by id: `--last` picks the newest thread a
/// home has registered for the directory, and a directory can hold two.
/// Nothing is started before `carry.release` says the old home has let go.
pub(super) fn profile_switch_op(pane: &PaneCodex, profile: u8, dir: &Path, thread: &str, cwd: Option<String>, carry: Carry) -> Option<pty_op::PtyOp> {
    resume_op("codex.profile_switch", format!("→ P{profile}"), pane, dir, thread, cwd, carry)
}

/// What a resume brings across besides the thread.
pub(super) struct Carry {
    /// The composer's unsent text: taken by this op, or by an earlier
    /// one that ended the TUI when `taken`.
    pub held: Arc<pty_op::Job>,
    pub taken: bool,
    /// A switch: called once the TUI is gone, then waited on until the
    /// old home has let go.
    pub release: Option<(pty_op::CallFn, Arc<pty_op::Job>)>,
    /// The model the thread goes on with (`-m`); None when nothing was
    /// ever observed, and the line then names none.
    pub model: Option<String>,
}

impl Carry {
    pub(super) fn fresh(model: Option<String>) -> Carry {
        Carry { held: pty_op::Job::new(), taken: false, release: None, model }
    }
}

/// Take an outdated codex TUI down and bring the same thread back
/// under the codex now installed (see `update`).
///
/// `codex` from the shell's PATH, which is where the installer puts the
/// current release.  The daemon keeps the thread and anything it is
/// running while no TUI is attached, so nothing but the screen is
/// redrawn.
pub(super) fn refresh_op(pane: &PaneCodex, home: &Path, thread: &str, cwd: Option<String>, to: super::update::Release) -> Option<pty_op::PtyOp> {
    let model = super::last_model::thread_model(home, thread);
    resume_op("codex.refresh", format!("↻ {to}"), pane, home, thread, cwd, Carry::fresh(model))
}

/// End the TUI and start `codex resume <thread>` under `home`, with
/// what was in the composer put back once the new one has drawn; in
/// between, wait for the old home's release when there is one.
pub(super) fn resume_op(name: &'static str, badge: String, pane: &PaneCodex, home: &Path, thread: &str, cwd: Option<String>, carry: Carry) -> Option<pty_op::PtyOp> {
    let mut cmd = pty_op::PtyCommand::new("codex").env("CODEX_HOME", home.to_str()?).arg("resume").arg(thread);
    if let Some(m) = &carry.model {
        cmd = cmd.arg("-m").arg(m.clone());
    }
    let flags = crate::plugins::handoff::launch_flags::for_start(Some(pane.sid), crate::plugins::handoff::Agent::Codex, cwd.as_deref());
    let line = flags.append(cmd).in_dir(cwd).clear_screen_first(true).to_bytes()?;
    let mut op = pty_op::PtyOp::new(name).hold_screen(true).badge(badge);
    if !carry.taken {
        op = op.step(pty_op::Step::capture_composer(Arc::clone(&carry.held)));
    }
    op = op
        .step(pty_op::Step::settle(Duration::from_millis(250)).named("hold_settle"))
        .step(
            pty_op::Step::terminate(pane.codex, libc::SIGTERM)
                .escalate_after(Duration::from_secs(3), libc::SIGKILL)
                .quit_first(pane.shell_pid, QUIT_KEYS.to_vec(), QUIT_WAIT)
                .quit_unless_busy(turn_running),
        );
    if let Some((gone, job)) = carry.release {
        // the worker decides at its own deadline, counted from the call;
        // this one only backs it up
        let wait = crate::plugins::peerbus::moving::RELEASE_WAIT + Duration::from_secs(10);
        op = op.step(pty_op::Step::call(gone).named(RELEASE_CLOCK)).step(pty_op::Step::await_job(job).timeout(wait).named(RELEASED));
    }
    flags.op(
        op.shell_line(pane.shell_pid, line, "resume")
            .step(
                pty_op::Step::await_quiet(Duration::from_millis(1500))
                    .after_bytes(2048)
                    .timeout(Duration::from_secs(30))
                    // a resumed thread still at work keeps its spinner
                    // going; past the floor the codex is up, and only the
                    // composer is left unrestored rather than typed mid-redraw
                    .or_drawn_late()
                    .named("first_frame"),
            )
            .step(pty_op::Step::await_process(pane.shell_pid, looks_like_codex).timeout(Duration::from_secs(5)))
            .step(pty_op::Step::restore_composer(carry.held)),
    )
}

/// What codex is told before it is signalled: Ctrl-C, twice, in one
/// write.  On an idle codex the first clears a draft (already captured)
/// or quits, and the second quits; codex then restores the terminal and
/// exits 0, where SIGTERM leaves it exiting 1 with the terminal raw.
/// One write, so both are read while codex still has the terminal raw:
/// a second Ctrl-C arriving once it has put the terminal back would be
/// a SIGINT to it.  Ctrl-C rather than `/quit`: typed text can land in
/// a draft the capture misread and be submitted, or its Enter approve
/// on an approval prompt, where Ctrl-C cancels the request.  A codex in the middle
/// of a turn asks what to do with the turn instead of quitting; the
/// second Ctrl-C dismisses that, and the signal follows the wait.
const QUIT_KEYS: &[u8] = b"\x03\x03";
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// A turn is running on pane `sid`'s thread, as peerbus last heard: the
/// keys would only bring up codex's "task is still running" choice, so
/// the signal goes without the wait.
pub(in crate::plugins) fn turn_running(sid: u64, codex: pidtree::ProcId) -> bool {
    crate::plugins::peerbus::threads().get(&sid).is_some_and(|v| v.codex == codex && v.turn_running)
}

/// The steps of a switch that start and await the old home's release.
pub(super) const RELEASE_CLOCK: &str = "release_clock";
pub(super) const RELEASED: &str = "old_home_released";

#[cfg(test)]
mod profile_menu_tests {
    use super::{profile_switch_op, Carry, PaneCodex};
    use std::path::Path;
    use std::sync::Arc;

    fn switching() -> Carry {
        Carry { release: Some((Arc::new(|| Ok(())), super::pty_op::Job::new())), ..Carry::fresh(Some("gpt-5.5".into())) }
    }

    fn pane(profile: u8) -> PaneCodex {
        PaneCodex {
            sid: 0,
            codex: marspot_proc::ProcId { pid: 4242, start_us: 0 },
            shell_pid: 4200,
            profile: Some(profile),
            argv: None,
        }
    }

    const THREAD: &str = "01a133f4-8e7b-7331-9630-9c40ff4b467f";

    fn line_of(op: &super::pty_op::PtyOp) -> String {
        op.steps
            .iter()
            .filter_map(|s| match &s.kind {
                super::pty_op::StepKind::Send(b) => Some(String::from_utf8_lossy(b).into_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_switch_resumes_the_thread_by_id_under_the_variable_the_alias_expands_to() {
        // `codexN` is an interactive shell alias; reproducing it would
        // depend on the user's rc file still defining it, in that
        // shell, at that moment.  What it expands to is a variable,
        // and that is what goes on the line.
        let op = profile_switch_op(&pane(1), 2, Path::new("/Users/x/.codex-profile-2"), THREAD, Some("/Users/x/work".into()), switching())
            .expect("op builds");
        let line = line_of(&op);
        assert!(line.contains("CODEX_HOME='/Users/x/.codex-profile-2'"), "{line}");
        assert!(line.contains(&format!("codex resume {THREAD} -m gpt-5.5")), "the thread's model, not config.toml's: {line}");
        assert!(!line.contains("--last"), "a directory can hold two threads: {line}");
        assert!(line.contains("cd '/Users/x/work'"), "{line}");
        // The pane's own screen is cleared first so the new session
        // does not paint over the old one's tail.  It goes out as a
        // shell `printf`, not a raw escape — the line is typed at a
        // shell, so the shell is what emits it.
        assert!(line.contains(r"printf '\033[H\033[2J'"), "{line}");
        // what was typed and not sent comes back after the first frame
        let kinds: Vec<&str> = op.steps.iter().map(|s| s.label).collect();
        let at = |l: &str| kinds.iter().position(|k| *k == l).unwrap_or_else(|| panic!("{l} in {kinds:?}"));
        assert!(at("capture_composer") < at("resume") && at("first_frame") < at("restore_composer"), "{kinds:?}");
        // the new home loads the thread only once the old one has let go
        // and its wait starts once the TUI is gone
        assert!(at("terminate") < at(super::RELEASE_CLOCK) && at(super::RELEASE_CLOCK) < at(super::RELEASED), "{kinds:?}");
        assert!(at(super::RELEASED) < at("resume"), "{kinds:?}");
        assert_eq!(op.badge.as_deref(), Some("→ P2"));
    }

    /// The pane's codex flags go with the switch, found by the pane.
    #[test]
    fn the_switch_keeps_the_pane_s_flags() {
        let _state = marspot_term::test_env::sandbox_state_dir();
        use crate::plugins::handoff::{Agent, launch_flags};
        launch_flags::give(91, Agent::Codex, vec!["--add-dir".into(), "/w/lib".into()]);
        let to = Path::new("/Users/x/.codex-profile-2");
        let line = line_of(&profile_switch_op(&PaneCodex { sid: 91, ..pane(1) }, 2, to, THREAD, None, switching()).expect("op builds"));
        assert!(line.contains(&format!("codex resume {THREAD} -m gpt-5.5 --add-dir /w/lib")), "{line}");
        let line = line_of(&profile_switch_op(&pane(1), 2, to, THREAD, None, switching()).expect("op builds"));
        assert!(!line.contains("--add-dir"), "another pane's: {line}");
    }

    #[test]
    fn codex_is_told_to_quit_before_it_is_signalled() {
        // codex ending itself puts the terminal back; a signal leaves it
        // exiting 1 with the terminal raw
        let op = profile_switch_op(&pane(1), 2, Path::new("/Users/x/.codex-profile-2"), THREAD, None, switching()).expect("op builds");
        let quit = op.steps.iter().find_map(|s| match &s.kind {
            super::pty_op::StepKind::Terminate { target, signal, escalate, quit } if target.pid == 4242 => {
                assert_eq!((*signal, *escalate), (libc::SIGTERM, Some((std::time::Duration::from_secs(3), libc::SIGKILL))));
                assert!(s.timeout.is_some_and(|t| t >= super::QUIT_WAIT + std::time::Duration::from_secs(3)), "{:?}", s.timeout);
                quit.clone()
            }
            _ => None,
        });
        let quit = quit.expect("the running codex is asked to quit, then signalled");
        assert_eq!((quit.shell, quit.keys.as_slice(), quit.wait), (4200, &b"\x03\x03"[..], std::time::Duration::from_secs(10)));
        let busy = quit.busy.expect("a running turn skips the keys");
        let view = |turn_running: bool| crate::plugins::peerbus::ThreadView { codex: pane(1).codex, home: "/h".into(), thread: THREAD.into(), idle: !turn_running, turn_running, ends: Default::default(), resume_unconfirmed_until: None };
        crate::plugins::peerbus::publish_threads([(7, view(true))].into_iter().collect());
        assert!(busy(7, pane(1).codex) && !busy(8, pane(1).codex), "the pane's own thread, by session");
        crate::plugins::peerbus::publish_threads([(7, view(false))].into_iter().collect());
        assert!(!busy(7, pane(1).codex));
        let kinds: Vec<&str> = op.steps.iter().map(|s| s.label).collect();
        let at = |l: &str| kinds.iter().position(|k| *k == l).unwrap();
        assert!(at("capture_composer") < at("terminate"), "the draft is read before the keys clear it: {kinds:?}");
    }

    #[test]
    fn a_refresh_resumes_the_same_thread_by_id_and_keeps_the_draft() {
        let release = super::super::update::Release::parse("0.164.0").unwrap();
        let op = super::refresh_op(
            &pane(1),
            Path::new("/Users/x/.codex-profile-1"),
            THREAD,
            Some("/Users/x/work/alt".into()),
            release,
        )
        .expect("op builds");
        let line = line_of(&op);
        assert!(line.contains("CODEX_HOME='/Users/x/.codex-profile-1'"), "{line}");
        assert!(line.contains("codex resume 01a133f4-8e7b-7331-9630-9c40ff4b467f"), "{line}");
        assert!(!line.contains("--last"), "{line}");
        assert!(line.contains("cd '/Users/x/work/alt'"), "{line}");
        let kinds: Vec<&str> = op.steps.iter().map(|s| s.label).collect();
        let at = |l: &str| kinds.iter().position(|k| *k == l).unwrap_or_else(|| panic!("{l} in {kinds:?}"));
        assert!(at("capture_composer") < at("resume"), "{kinds:?}");
        assert_eq!(kinds.last(), Some(&"restore_composer"), "{kinds:?}");
        assert_eq!(op.badge.as_deref(), Some("↻ 0.164.0"));
    }

    #[test]
    fn a_thread_that_cannot_go_on_a_command_line_gets_no_refresh() {
        let release = super::super::update::Release::parse("0.164.0").unwrap();
        let op = super::refresh_op(&pane(1), Path::new("/Users/x/.codex-profile-1"), "x; rm -rf ~", None, release);
        assert!(op.is_none());
    }

    /// A switch or a refresh whose line the shell would refuse fails
    /// before codex is asked to quit or signalled.
    #[test]
    fn a_switch_and_a_refresh_the_shell_would_refuse_leave_codex_running() {
        use crate::plugins::pty_op::shell_back_tests::{assert_checked_before_ending, assert_refused_before_ending};
        let _state = marspot_term::test_env::sandbox_state_dir();
        let to = Path::new("/Users/x/.codex-profile-2");
        let switch = profile_switch_op(&pane(1), 2, to, THREAD, None, switching()).expect("op builds");
        assert_checked_before_ending(&switch, 4200, pane(1).codex);
        assert_refused_before_ending(switch, 4242);
        let release = super::super::update::Release::parse("0.164.0").unwrap();
        let refresh = super::refresh_op(&pane(1), to, THREAD, None, release).expect("op builds");
        assert_checked_before_ending(&refresh, 4200, pane(1).codex);
        assert_refused_before_ending(refresh, 4242);
    }
}
