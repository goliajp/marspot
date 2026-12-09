// CARVE-OUT: pre-existing file: idle reclamation evidence and the park and restore script; shrink on every touch
//! When a pane's claude is reclaimed, and what it takes to bring it
//! back.
//!
//! A session left sitting costs hundreds of megabytes; reclaiming one
//! the user is still reading costs them their place.  What this module
//! holds is the evidence side of that trade — how long quiet is quiet,
//! what counts as work in flight, what a parked pane remembers — and
//! the script that parks and restores.

use std::time::{Duration, SystemTime};

use super::*;

/// How long a pane must hold a quiet state before its claude is
/// reclaimed, and the knob to change or disable it.
///
/// Default half an hour.  The cost model has not changed — the prompt
/// cache's TTL is an hour, so reclaiming before it expires means the
/// next request re-sends the transcript that a warm cache would have
/// covered — but that cost is bounded and one-off, while 340 MB per
/// session is not, and a session woken by focus pays it anyway.
///
/// The user owns this one, so it comes from `settings.toml` and is
/// re-read on the pane sweep — changing it takes effect within the
/// second, with nothing restarted.
///
/// `MARSPOT_CC_IDLE_HIBERNATE_S` still overrides, and still wins: the
/// sandbox scripts and soak tests set it, and an env var is the right
/// shape for "this process, this run" against a file that means "what
/// the user wants, always".  `=0` turns it off entirely.
pub(super) fn hibernate_after() -> Option<Duration> {
    if let Some(secs) = std::env::var("MARSPOT_CC_IDLE_HIBERNATE_S")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        return (secs > 0).then(|| Duration::from_secs(secs));
    }
    marspot::settings::get().reclaim_after()
}

/// How far back the CPU baseline is kept before being replaced.
///
/// The scan runs every ~2 s, and the first version replaced the
/// baseline on every pass — so the delta always spanned one scan and
/// the "sample must span at least 30 s" gate could never pass.  Live
/// proof: a pane sat past the one-hour threshold logging
/// `cpu sample spans only 2s`, i.e. reclamation would never have
/// fired at all.  Holding the baseline for a minute makes the delta
/// mean "cpu burned in the last minute", which is the question.
pub(super) const CPU_BASELINE_WINDOW: Duration = Duration::from_secs(60);

/// How long a fresh dormant record is immune to being judged by a scan.
///
/// SIGTERM is not instantaneous: claude flushes its transcript and
/// exits over several seconds, and every scan in that window still
/// finds it in the process table and still holds its binding.  Read
/// literally, that binding says "claude is back" — which drops the
/// record that was just written, and with it the pane's wake path.
///
/// Comfortably longer than the observed exit (a couple of ticks) and
/// far shorter than anything a person would notice.  The cost of being
/// too generous is a record that lingers a few seconds after a wake;
/// arming already asks the kernel whether the pane really has no
/// claude, so a lingering record cannot misfire.
pub(super) const KILL_GRACE: Duration = Duration::from_secs(15);

/// Processes a resting claude keeps around, measured on this host:
/// an MCP server per session (`smix-mcp`, and `marspot-peer`, the one
/// marspot injects), a language server it started (`rust-analyzer` and
/// its proc-macro helper, `sourcekit-lsp`, `clangd`), and `caffeinate`
/// (short-lived, respawned).  None of them is work.
///
/// Anything else under claude IS work: a background task, a watcher,
/// a dev server, a `tail -f` a monitor is following.  Measured on a
/// live session: `zsh → cargo-fuzz + tail`, all at **0.0 % CPU** —
/// which is exactly why the CPU gate cannot be the only one.  Killing
/// claude kills that whole tree.
///
/// The list is a name allowlist, so it fails in the safe direction:
/// an unrecognised helper (a new MCP server, another language server)
/// reads as work and the session simply is not reclaimed.  The
/// opposite default would silently kill somebody's build.
pub(crate) fn is_resting_helper(row: &pidtree::ProcRow, has_children: bool) -> bool {
    let name = row.comm.as_str();
    // the `marspot-peer mcp` claude starts shares its process group; a cli
    // call the Bash tool exec'd in place of its shell leads its own group
    if name.contains("-mcp") || name.starts_with("mcp-") || (name == "marspot-peer" && row.pgid != row.pid) {
        return true;
    }
    // language servers claude starts live as long as the session: no task
    if name.starts_with("rust-analyzer")
        || name.ends_with("-language-server")
        || name.ends_with("-lsp")
        || name == "clangd"
    {
        return true;
    }
    if name == "caffeinate" {
        return true;
    }
    // claude keeps one shell around per session; an empty one is
    // furniture, one with something under it is a job in flight.
    if matches!(name, "zsh" | "bash" | "sh") && !has_children {
        return true;
    }
    false
}

/// Does this session have work of its own running?  The names of the
/// processes under `claude_pid` that are; none means no.
pub(super) fn work_in_flight(claude_pid: i32, table: &pidtree::ProcTable) -> Vec<String> {
    let descendants = table.descendants(claude_pid);
    let has_children = |pid: i32| table.children(pid).next().is_some();
    descendants
        .iter()
        .filter(|d| {
            // A helper's own children (rust-analyzer's proc-macro server)
            // ride along with it; judge each row on its own name first.
            !is_resting_helper(d, has_children(d.pid))
                && !descendants.iter().any(|parent| {
                    parent.pid == d.ppid && is_resting_helper(parent, has_children(parent.pid))
                })
        })
        .map(|d| d.comm.clone())
        .collect()
}

/// Is this session waiting on its own timer rather than on the user?
///
/// A `/loop` autorun schedules its next wake from inside claude —
/// nothing shows up in the process table, the transcript stops, and
/// the pane looks exactly like one waiting for a person.  Reclaiming
/// it kills the loop.  The one trace it leaves is the tool call, so
/// that is what this looks for in the tail window.
///
/// Heuristic and deliberately sticky: a stale hit means a session is
/// not reclaimed, which costs memory; a miss means someone's
/// autonomous run dies.
pub(super) fn tail_mentions_own_timer(text: &str) -> bool {
    text.contains("\"name\":\"ScheduleWakeup\"") || text.contains("<<autonomous-loop")
}

/// CPU a claude subtree may burn during the observation window and
/// still count as idle.  Not zero: an idling MCP server and a language
/// server both tick over.  2 s across the 60 s window is about 3 % of a
/// core; the CPU reading used to be mach ticks taken as nanoseconds,
/// which on Apple silicon (41.7 ns a tick) made the old 50 ms about this, and the
/// reclaim has run at this value since.
pub(super) const IDLE_CPU_TOLERANCE_NS: u64 = 2_000_000_000;

/// The pane's shell pid, from the registry as last observed.  0 when
/// the session is gone — the callers treat that as "cannot tell", which
/// is the honest reading.
pub(super) fn shell_pid_for(sid: u64) -> i32 {
    crate::observe::shared().latest().shell_pid(sid)
}

/// What this plugin reports for a pane it has no live binding in.
///
/// "No claude here" and "a claude was reclaimed from here and can be
/// restored" look identical from the outside — same absent process,
/// same shell at the same prompt — and they are not the same thing at
/// all.  Reporting them apart is what lets the state machine (and any
/// second layer built on it) see that a pane owes a restore, instead
/// of that fact living in a plugin-private set nobody else can read.
pub(super) fn activity_for_unbound(sid: u64, dormant: &[DormantRecord]) -> CcActivity {
    if dormant.iter().any(|d| d.shelld_sid == sid) {
        CcActivity::Dormant
    } else {
        crate::plugins::kimi::activity(sid).unwrap_or(CcActivity::Absent)
    }
}

/// The chrome a held pane is frozen at.
///
/// A reclamation is supposed to be invisible: the picture stands still
/// at the frame the user left, and everything drawn *around* that
/// picture has to stand still with it, or the pane announces what is
/// happening to it even though its cells never moved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct FrozenLook {
    pub(super) badge: String,
    pub(super) title: String,
}

/// What a dormant pane needs to wake itself up again, persisted so it
/// survives an L1 self-execv (which drops every PaneSession).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DormantRecord {
    pub(super) shelld_sid: u64,
    pub(super) uuid: String,
    pub(super) profile_num: u8,
    /// The config dir observed on the live process, so a wake after a
    /// restart still resumes under the same account.
    pub(super) config_dir: Option<String>,
    /// The directory the session lives in, so a wake after a restart
    /// does not move it.
    ///
    /// `claude --resume` binds what it reopens to the directory it
    /// runs in. Without this the wake resumes wherever the pane's
    /// shell is standing, which is how a session came back under
    /// another project's rules.
    pub(super) project_dir: Option<String>,
    /// The model and effort it was running with, so it wakes on them
    /// rather than on its profile's default.
    pub(super) choice: CliChoice,
    /// When this pane was parked.  A record may only be judged
    /// ("is the program back?") by a scan that ran AFTER it was
    /// created — the scan that triggers the reclamation was taken
    /// while the program was still alive, so judging by it drops the
    /// record the instant it is made.  That shipped: `dormant.tsv`
    /// came out empty and the wake path would not have survived a
    /// restart.
    pub(super) created_at: SystemTime,
}



/// "We could not tell which profile this session belongs to."
///
/// Set when the badge reads `P?` (an unrecognised `CLAUDE_CONFIG_DIR`
/// shape) or when the env could not be read at all.  It is a refusal
/// marker, not a default: resuming under the wrong profile puts the
/// session in front of a different account.
pub(super) const PROFILE_UNKNOWN: u8 = u8::MAX;

/// Serialise the dormant set, one record per line.  Hand-rolled
/// because it is three fields and the project does not take a
/// serialisation dependency for that.
pub(super) fn encode_dormant(records: &[DormantRecord]) -> String {
    let mut s = String::new();
    for r in records {
        let secs = r
            .created_at
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            r.shelld_sid,
            r.uuid,
            r.profile_num,
            secs,
            r.config_dir.as_deref().unwrap_or(""),
            r.project_dir.as_deref().unwrap_or(""),
            r.choice.model.as_deref().unwrap_or(""),
            r.choice.effort.as_deref().unwrap_or("")
        ));
    }
    s
}

pub(super) fn decode_dormant(text: &str) -> Vec<DormantRecord> {
    text.lines()
        .filter_map(|line| {
            let mut it = line.split('\t');
            let sid = it.next()?.parse::<u64>().ok()?;
            let uuid = it.next()?.to_string();
            let profile = it.next()?.parse::<u8>().ok()?;
            // 4th column added later; a file without it decodes as
            // epoch, i.e. "old enough to be judged", which is the
            // right answer for a record from a previous process.
            let created_at = it
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .map(|s| std::time::UNIX_EPOCH + Duration::from_secs(s))
                .unwrap_or(std::time::UNIX_EPOCH);
            let config_dir = it.next().map(|s| s.to_string());
            let project_dir = it.next().map(|s| s.to_string());
            // 7th and 8th columns. A row without them wakes on the
            // profile's default, as it did before; a reader older than
            // them stops at the 6th.
            let model = it.next().filter(|m| cli_model_ok(m)).map(str::to_string);
            let effort = it.next().filter(|e| cli_effort_ok(e)).map(str::to_string);
            // A uuid is the only field that can be typo'd into
            // something dangerous (it lands in a shell command), so it
            // is checked here rather than at the write site.
            (!uuid.is_empty()
                && uuid.len() <= 64
                && uuid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            .then_some(DormantRecord {
                shelld_sid: sid,
                uuid,
                profile_num: profile,
                // 5th column, added with the config-dir resume; an
                // older row without it falls back to the plain entry
                // point, which is the default profile.
                config_dir: config_dir.filter(|d| !d.is_empty() && pty_op::shell_safe(d)),
                // 6th column. A row from before it decodes as absent,
                // which is the behaviour it had: resume where the
                // shell stands. The check is the quoting rule, not
                // `shell_safe` -- a directory may hold a space or a
                // `$` and mean nothing by it.
                project_dir: project_dir.filter(|d| pty_op::quotable(d)),
                choice: CliChoice { model, effort },
                created_at,
            })
        })
        .collect()
}

/// How long claude's output must stay still before its first frame
/// counts as finished.
///
/// Wall-clock, not ticks.  `on_tick` rides the redraw pump: ~250 ms
/// when the window is idle, but 16 ms while a pane is producing
/// frames — which is exactly the situation a wake is in.  Counting
/// three ticks meant 48 ms of silence, short enough to land in the
/// pause between claude's banner and its first paint, and the freeze
/// lifted there.  A duration is the same length whatever the cadence.
///
/// 2026-08-03 — raised from 500 ms.  claude does not paint a resumed
/// session in one go: it draws, pauses to read more of the transcript,
/// redraws, settles.  Half a second of silence is inside those pauses,
/// so the freeze lifted onto a half-built screen and the user watched
/// the rest of it arrive — the wake was over in 1.9 s on a session
/// that takes several to settle.  The point of the freeze is that the
/// only transition anyone sees is old frame → finished frame, so the
/// still-window has to be longer than claude's own pauses.  Waiting
/// too long costs nothing visible: what is on screen is the picture
/// the user left.  `WAKE_WATCHDOG` bounds the pathological case.
pub(super) const WAKE_QUIET_FOR: Duration = Duration::from_millis(1_500);

/// How long the hold gets to reach L3 before the signal is sent.
///
/// The request crosses two process boundaries (L1 → L2 → L3), each a
/// channel drained on its own loop; the signal crosses none.  Sub-
/// millisecond in practice, and the whole wait is invisible — the pane
/// is already showing the frame it will keep.
pub(super) const HOLD_SETTLE: Duration = Duration::from_millis(250);


/// Upper bound on holding the keyboard.  A resume that never draws
/// (claude missing, profile dir gone, PATH broken) must still give the
/// pane back rather than lock it forever.
pub(super) const WAKE_WATCHDOG: Duration = Duration::from_secs(30);






/// The reclamation script: hold the picture, take claude down, park
/// until the user comes back, then put it back the way it was.
///
/// This was a 200-line state machine.  What is left is the two things
/// that are actually claudecode's opinion — the command line, and what
/// counts as "claude is back" — with the sequencing, the deadlines, the
/// escalation and the cleanup owned by [`pty_op`](crate::plugins::pty_op).
///
/// `None` when the session's profile cannot be quoted or its model is
/// not known: a session that comes back under a *different account* or
/// model is worse than one left running, so there is no fallback line.
pub(super) fn reclaim_op(
    uuid: &str,
    config_dir: Option<&str>,
    // None for a re-armed run, which starts at the park
    claude: Option<pidtree::ProcId>,
    shell_pid: i32,
    // where the session lives, so bringing it back does not move it
    project_dir: Option<&str>,
    // the model and effort it was running with
    choice: &CliChoice,
    sid: u64,
) -> Option<pty_op::PtyOp> {
    // Same rule as `profile_cycle_op`: a session we cannot name cannot
    // be brought back, and taking claude down without a resume line
    // would lose it outright.
    if uuid.is_empty() {
        return None;
    }
    let mut cmd = pty_op::PtyCommand::new("claude").clear_screen_first(true);
    if let Some(dir) = config_dir {
        cmd = cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    cmd = crate::plugins::peerbus::claude_mcp::with_config(cmd);
    // No submit receipt hook -- see `receipts::claude_settings_arg`.
    // Brought back where it lives. Same reason as the profile switch:
    // `--resume` binds the session to the directory it is run from, and
    // the pane's shell may have wandered since it started.
    cmd = cmd.arg("--resume").arg(uuid).in_dir(project_dir);
    // Woken on the model it was on, never the shared settings file's
    // default: without one there is no line. Quoted: `[1m]` is a glob
    // to a shell.
    cmd = cmd.arg("--model").quoted_arg(choice.model.clone()?);
    cmd = cmd.arg("--effort").arg(super::launch_model::effort_or_default(choice.effort.as_deref()).to_string());
    let flags = crate::plugins::handoff::launch_flags::for_start(Some(sid), crate::plugins::handoff::Agent::Claude, project_dir);
    let line = flags.append(cmd).to_bytes()?;
    // Reclaiming parks claude and brings it back later. Anything the
    // person had typed and not sent lives in the process being parked,
    // so it is read now and handed back when the new one has painted.
    let held = pty_op::Job::new();
    let mut op = pty_op::PtyOp::new("cc.reclaim")
            .hold_screen(true)
            // what input refused while claude loads is told to wait for
            .wake_bound(WAKE_WATCHDOG)
            // Same rule as the switch: the person's half-written
            // sentence travels, marspot's own words do not.
            .step(
                pty_op::Step::capture_composer(std::sync::Arc::clone(&held))
                    .disowning(super::resume_word()),
            )
            // No Esc hatch: bailing out mid-park would leave a pane with
            // no claude and no wake armed, which is strictly worse than
            // waiting.  The wake itself takes ~2 s.
            .escape_hatch(false)
            // No badge of its own: the corner keeps saying what it said before
            // (`ClaudecodePlugin::held`); the log and `dormant.tsv` name the parked pane.
            // Let the hold reach L3 before anything can draw.  That
            // request crosses two process boundaries; the signal crosses
            // none, and sent together the signal wins — claude's parting
            // `Resume this session with: …` and the shell's prompt both
            // land on screen.
            .step(pty_op::Step::settle(HOLD_SETTLE).named("hold_settle"));
    if let Some(id) = claude {
        op = op.step(pty_op::Step::terminate(id, libc::SIGTERM).escalate_after(Duration::from_secs(3), libc::SIGKILL));
    }
    flags.op(
        op.step(pty_op::Step::await_user().named(RECLAIM_PARK_LABEL))
            // Between parking and the user coming back, the session can
            // return by other means — a second wake armed on the same
            // pane, the user starting it themselves.  Typing then puts
            // `claude --resume …` into the running session's prompt,
            // where it sits as text they have to delete.  Seen on the
            // real machine, twice in one day.
            .shell_line_unless(shell_pid, line, "resume", pty_op::Step::stop_if_process(shell_pid, looks_like_claudecode))
            .step(pty_op::Step::await_process(shell_pid, looks_like_claudecode))
            .step(pty_op::Step::watch_process(shell_pid, looks_like_claudecode))
            .step(
                pty_op::Step::await_quiet(WAKE_QUIET_FOR)
                    .after_bytes(FIRST_FRAME_BYTES)
                    .timeout(WAKE_WATCHDOG)
                    // a session with background work picks it up again
                    // on waking, and its spinner keeps the pane moving
                    .or_composer()
                    // still repainting a long history is awake, just not typed into
                    .or_drawn_late()
                    .named("first_frame"),
            )
            // Their sentence back where they left it.
            .step(pty_op::Step::restore_composer(held)),
    )
}

/// How much output counts as "it has drawn its first frame".
///
/// The process exists within milliseconds of the resume line — a fork
/// and an exec — but claude then reads the whole transcript before it
/// paints, and that pause is seconds long.  During it the terminal has
/// seen only the screen clear and a handful of mode sets, so "output
/// happened and then stopped" is true while the screen is *blank*.
/// Lifting the freeze there is the black flash the user kept seeing.
///
/// A real first frame is tens of kilobytes of text and colour; startup
/// noise is a few hundred bytes.  Two kilobytes sits between them with
/// room on both sides.
pub(super) const FIRST_FRAME_BYTES: u64 = 2048;

/// Where a re-armed run picks up: an L1 restart replaces this process
/// while the pane stays parked, so the new run must not kill anything
/// again — it starts at the step that waits for the user.
///
/// A label, not a position. This was `= 2`, and adding a step in
/// front of it moved the step it named without changing the number:
/// a re-arm would have resumed in the middle of the teardown.
pub(super) const RECLAIM_PARK_LABEL: &str = "reclaim_park";

#[cfg(test)]
mod park_label_tests {
    use super::*;

    /// The park step is findable by the name the re-arm looks for.
    ///
    /// The lookup falls back to step 0 when the name is missing, which
    /// would send a re-armed run through the teardown again instead of
    /// parking it -- killing a claude that is already gone and typing
    /// a resume nobody asked for. A name that does not resolve is
    /// worse than the number it replaced, so it is checked here rather
    /// than trusted.
    #[test]
    fn the_park_step_answers_to_its_name() {
        let known = CliChoice { model: Some("claude-opus-5-5".into()), effort: None };
        let op = reclaim_op("aaaa-bbbb", None, None, 1234, None, &known, 0).expect("a script");
        let at = op.index_of(RECLAIM_PARK_LABEL).expect("the park step is named");
        assert!(at > 0, "the park is not the first step; it follows the teardown");
        assert_eq!(op.index_of("no-such-step"), None, "and the lookup can fail");
    }
}
