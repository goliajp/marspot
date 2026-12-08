//! Folder trust across an account switch.
//!
//! Claude keeps "you trusted this folder" per profile, in the profile's
//! `.claude.json`, so a session moved to a profile that never opened the
//! folder comes back to the trust dialog instead of the conversation,
//! with the pane held and its keys locked by the switch.
//!
//! The pane was running claude in that folder before the switch, and a
//! folder some profile has a trust record for, under exactly that path,
//! is carried to the new profile before claude starts there: the one
//! key, written by rename.  A record for a directory above is not
//! counted: claude walks up from the folder only as far as its
//! repository's root, a bound this does not reproduce.  Claude rewrites
//! that file at any time and may lose the key again, so the dialog is
//! also answered on screen, inside the switch, under the same rule.
//! The bypass-permissions question is answered only when the session ran
//! in bypass mode before the switch.  Claude asking whether to copy the
//! session to the account it now runs under is answered yes, with its
//! confirmation: the switch moved it there; one whose choices are not all
//! read, or the one asked with an API key on, is not.  A dialog no rule answers ends
//! the switch with a note on the pane naming what to answer by hand, and
//! the pane unlocked.

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use marspot_peer::control::AgentKind;

use super::trust_json::{accepted, with_accepted};
use crate::plugins::helpers::dialogs::{Ask, Look, Press, account_question, look};
use crate::plugins::pty_op::{self, PtyOp, answer::{Answer, Answerer}};

pub(super) fn config_of(home: &Path, profile: u8) -> PathBuf {
    home.join(format!(".claude-profile-{profile}/.claude.json"))
}

fn read(path: &Path) -> Option<marspot_json::Value> {
    marspot_json::parse(&std::fs::read_to_string(path).ok()?).ok()
}

/// The profile whose config trusts exactly `dir`: another one first,
/// else `to` itself.  None: no profile trusts it.
pub(super) fn trusted_by(home: &Path, to: u8, dir: &str) -> Option<u8> {
    let profiles = super::profiles::discover_profiles_in(home);
    let others = profiles.iter().copied().filter(|&n| n != to);
    others.chain([to]).find(|&n| read(&config_of(home, n)).is_some_and(|v| accepted(&v, dir)))
}

/// What carrying the key into a profile's config did.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Carried {
    /// The key was already there.
    Already,
    Written,
}

/// Set the key for `dir` in `config`, by temp file and rename, leaving
/// every other byte as it was.
pub(super) fn carry(config: &Path, dir: &str) -> Result<Carried, String> {
    // a link is written through, not replaced
    let real = std::fs::canonicalize(config).map_err(|e| format!("{}: {e}", config.display()))?;
    if let Some(dir) = real.parent() {
        clear_left_behind(dir);
    }
    let old = std::fs::read_to_string(&real).map_err(|e| e.to_string())?;
    let parsed = marspot_json::parse(&old)?;
    if accepted(&parsed, dir) {
        return Ok(Carried::Already);
    }
    let new = with_accepted(&old, dir).ok_or("not shaped as claude writes it")?;
    let mode = std::fs::metadata(&real).map_err(|e| e.to_string())?.permissions().mode() & 0o7777;
    let name = TmpName::new();
    let tmp = real.with_file_name(name.file());
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(new.as_bytes())?;
            f.sync_all()
        })
        .map_err(|e| e.to_string())
        // claude may have saved it meanwhile; its write stands
        .and_then(|()| match std::fs::read(&real) {
            Ok(now) if now == old.as_bytes() => Ok(()),
            Ok(_) => Err("changed while it was written".to_string()),
            Err(e) => Err(e.to_string()),
        })
        .and_then(|()| std::fs::rename(&tmp, &real).map_err(|e| e.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| Carried::Written)
}

const TMP_PREFIX: &str = ".claude.json.marspot-";

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
/// The numbers of this process's temp files being written now: one per
/// carry running, so as many as there are threads carrying.
static IN_FLIGHT: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The name of one carry's temp file, `<prefix><pid>-<n>.tmp`, `n` new
/// for each carry, so carries on two threads never share one; counted
/// as being written until dropped.
pub(super) struct TmpName(u64);

impl TmpName {
    pub(super) fn new() -> Self {
        let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        IN_FLIGHT.lock().unwrap().push(n);
        Self(n)
    }

    pub(super) fn file(&self) -> String {
        format!("{TMP_PREFIX}{}-{}.tmp", std::process::id(), self.0)
    }
}

impl Drop for TmpName {
    fn drop(&mut self) {
        IN_FLIGHT.lock().unwrap().retain(|&n| n != self.0);
    }
}

/// `(pid, n)` of a temp file name of [`carry`]: `<pid>-<n>`, or `<pid>`
/// alone as builds before the number wrote it.
fn tmp_owner(name: &str) -> Option<(i32, Option<u64>)> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = name.strip_prefix(TMP_PREFIX)?.strip_suffix(".tmp")?;
    let (pid, n) = rest.split_once('-').map_or((rest, None), |(p, n)| (p, Some(n)));
    if !digits(pid) || n.is_some_and(|n| !digits(n)) {
        return None;
    }
    Some((pid.parse().ok()?, n.map(str::parse).transpose().ok()?))
}

/// The temp files of [`carry`] in `dir` that no write is using: their
/// writer died before its rename.  One under a pid no process has, or
/// one under this process's own pid that no carry of it is writing now;
/// only names of exactly that pattern.
fn clear_left_behind(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let me = std::process::id() as i32;
    for e in entries.flatten() {
        let Some((pid, n)) = e.file_name().to_str().and_then(tmp_owner) else { continue };
        let in_use = if pid == me {
            n.is_some_and(|n| IN_FLIGHT.lock().unwrap().contains(&n))
        } else {
            marspot_proc::pid_is_alive(pid)
        };
        if in_use {
            continue;
        }
        let said = match std::fs::remove_file(e.path()) {
            Ok(()) => format!("removed {}, left by pid {pid}", e.path().display()),
            Err(err) => format!("{} left by pid {pid} not removed: {err}", e.path().display()),
        };
        marspot::lx_info!("cc.switch_trust", &said);
    }
}

/// What the switch knows about the pane it moves.
pub(super) struct Before {
    pub home: PathBuf,
    pub to: u8,
    /// Where claude ran, and runs again.
    pub dir: String,
    /// The session ran in bypass mode.
    pub bypass: bool,
}

/// Whether session `uuid` of pane `sid`, recorded under `config`, runs
/// in bypass mode: its record and its status line both say so.
pub(super) fn ran_in_bypass(config: &Path, uuid: &str, sid: u64) -> bool {
    bypass_in(config, uuid, marspot::pane_read::screen(sid, 0).ok().as_deref())
}

/// [`ran_in_bypass`] with the pane's screen as read: `screen`.
pub(super) fn bypass_in(config: &Path, uuid: &str, screen: Option<&str>) -> bool {
    use marspot_adapters::claude::permission::{mode_in, mode_shown};
    use marspot_agent::types::class::{Class, lower};
    const TAIL: u64 = 256 * 1024;
    let written = crate::plugins::handoff::history::claude_transcript(config, uuid).and_then(|p| {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(p).ok()?;
        f.seek(SeekFrom::Start(f.metadata().ok()?.len().saturating_sub(TAIL))).ok()?;
        let mut raw = Vec::new();
        f.read_to_end(&mut raw).ok()?;
        mode_in(&String::from_utf8_lossy(&raw))
    });
    let shown = screen.and_then(mode_shown);
    lower(written, shown) == Some(Class::Bypass)
}

/// `op` with the key carried before the step named `resume` and the
/// dialogs answered after it.
pub(super) fn arm(op: PtyOp, b: Before) -> PtyOp {
    let trusted = Arc::new(AtomicBool::new(false));
    let carry_step = {
        let (trusted, home, dir, to) = (Arc::clone(&trusted), b.home.clone(), b.dir.clone(), b.to);
        pty_op::Step::call(Arc::new(move || {
            prepare(&home, to, &dir, &trusted);
            Ok(())
        }))
        .named("carry_trust")
    };
    let mut op = op.answering(Answerer::new(answers(Some(PathBuf::from(&b.dir)), trusted, b.bypass)));
    let at = op.index_of("resume").unwrap_or(op.steps.len());
    op.steps.insert(at, carry_step);
    op
}

/// `op` for a pane whose folder is not known: only the account dialogs
/// are answered, a trust or bypass one is left to the person.
pub(super) fn arm_unplaced(op: PtyOp) -> PtyOp {
    op.answering(Answerer::new(answers(None, Arc::new(AtomicBool::new(false)), false)))
}

/// The carry itself; a failure leaves the dialog to the screen.
fn prepare(home: &Path, to: u8, dir: &str, trusted: &AtomicBool) {
    let Some(by) = trusted_by(home, to, dir) else {
        marspot::lx_info!("cc.switch_trust", &format!("P{to}: no profile trusts {dir}; not carried"));
        return;
    };
    trusted.store(true, Ordering::Relaxed);
    let said = match carry(&config_of(home, to), dir) {
        Ok(Carried::Already) => format!("P{to} already trusts {dir}"),
        Ok(Carried::Written) => format!("P{to} now trusts {dir}, as P{by} does"),
        Err(e) => format!("P{to}: trust for {dir} not written ({e}); the dialog is answered on screen"),
    };
    marspot::lx_info!("cc.switch_trust", &said);
}

/// The note for an account question whose choices are not all read, or
/// the one asked with an API key on, which is never answered here.
const ACCOUNT_UNREAD: &str = "claude asks which account this session continues as; answer it in the pane";

/// How long a question must stay up after its Enter to count as asked
/// again: claude may draw it once more as it takes the answer and take
/// it down a moment later.
const ASKED_AGAIN_AFTER: Duration = Duration::from_secs(3);

/// The on-screen answers: one Enter per question, and only the questions
/// this switch may answer; any other one, or one still up after its
/// Enter, is the person's, and the note says which.  A session of
/// another account is copied: every profile is the owner's own.
pub(super) fn answers(dir: Option<PathBuf>, trusted: Arc<AtomicBool>, bypass: bool) -> pty_op::answer::LookFn {
    // questions Enter went to, and the arrow keys pressed in each
    let state: Mutex<(Vec<Ask>, Vec<(Ask, usize)>)> = Mutex::new((Vec::new(), Vec::new()));
    Arc::new(move |screen: &str, since_key: Option<Duration>| {
        // the conversation is up: what reads like a dialog is quoted in it
        if pty_op::composer_on_screen(screen) {
            return Answer::Nothing;
        }
        let d = match look(AgentKind::Claude, screen, None) {
            Look::Ask(d) => d,
            _ if account_question(screen) => return Answer::Stop(ACCOUNT_UNREAD.to_string()),
            _ => return Answer::Nothing,
        };
        if dir.is_none() && matches!(d.ask, Ask::Trust | Ask::Bypass) {
            return Answer::Stop(format!("the folder is not known; answer the {} dialog in the pane", d.ask.word()));
        }
        let mut state = state.lock().unwrap();
        let (entered, arrows) = &mut *state;
        let moved = arrows.iter().find(|(a, _)| *a == d.ask).map_or(0, |(_, n)| *n);
        let folder = dir.as_deref().map_or(String::new(), |p| p.display().to_string());
        let left = match d.ask {
            _ if entered.contains(&d.ask) && since_key.is_some_and(|t| t < ASKED_AGAIN_AFTER) => {
                return Answer::Again(ASKED_AGAIN_AFTER);
            }
            _ if entered.contains(&d.ask) => Some(format!(
                "claude asks about {} again: still up {} s after it was answered; answer it in the pane",
                d.ask.word(),
                ASKED_AGAIN_AFTER.as_secs()
            )),
            _ if d.press() != Press::Enter && moved >= d.options.len() => {
                let (ask, yes) = (d.ask.word(), &d.options[d.yes]);
                Some(format!("the cursor of the {ask} dialog does not reach yes (\"{yes}\"); answer it in the pane"))
            }
            Ask::Trust if !trusted.load(Ordering::Relaxed) => {
                Some(format!("{folder} needs trusting by hand: no account has trusted it; answer the trust dialog in the pane"))
            }
            Ask::Trust if !dir.as_deref().is_some_and(|p| d.is_about(p)) => {
                Some(format!("claude asks to trust {}, not {folder}; answer it in the pane", d.dirs_text()))
            }
            Ask::Bypass if !bypass => Some(
                "bypass permissions mode needs confirming by hand: the session did not run in it; answer it in the pane"
                    .to_string(),
            ),
            _ => None,
        };
        if let Some(note) = left {
            return Answer::Stop(note);
        }
        let press = d.press();
        match arrows.iter_mut().find(|(a, _)| *a == d.ask) {
            _ if press == Press::Enter => entered.push(d.ask),
            Some((_, n)) => *n += 1,
            None => arrows.push((d.ask, 1)),
        }
        let about = match d.ask {
            Ask::Owner | Ask::OwnerCopy => format!("toward \"{}\"", d.options[d.yes]),
            Ask::Trust | Ask::Bypass => format!("about {folder}"),
        };
        Answer::Press(press.bytes(), format!("{} dialog {about}: {press:?}", d.ask.word()))
    })
}
