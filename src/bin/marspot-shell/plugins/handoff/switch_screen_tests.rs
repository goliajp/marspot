//! Pane 488 on 2026-12-14, handed from codex to claude P3: claude
//! resumed a session another account had started and asked which
//! account to go on as, its cursor on "Exit Claude Code".  The handoff
//! did not read the question, pasted the handover into it and pressed
//! Enter, which exited claude.  The recorded screen, replayed: the
//! question is answered toward the copy, the pane goes on in the copy,
//! and nothing is typed into a question no rule answers.

use std::sync::Arc;

use marspot::shell_proto::BusyEnd;
use marspot_term::test_env::{StateSandbox, sandbox_state_dir};

use super::*;
use crate::plugins::helpers::dialogs::{Ask, Look, Press, account_question, look};
use crate::plugins::pty_op::tests::quiet_tests::dialog_drive::{DialogRan, Question, Then, run_dialogs_at};
use crate::plugins::pty_op::{OpOutcome, box_up, screen_of};

/// Claude's output from the line that started it to its question, as
/// the pane recorded it: the conversation it drew first is blanked out
/// letter by letter, the account named is `owner@example.com`.
const OWNER_DIALOG: &[u8] = include_bytes!("fixtures/claude-owner-dialog.raw");
/// The same claude 2.1.346 started fresh a minute later, up to its
/// first input box.
const INPUT_BOX: &[u8] = include_bytes!("fixtures/claude-input-box.raw");
/// Pane 488's size.
const COLS: u16 = 77;
const ROWS: u16 = 74;

const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";
const ENTER: &[u8] = b"\r";
const SID: u64 = 488;
const CLAUDE: i32 = 4321;
const COPY: &str = "Copy to owner@example.com and continue";

fn keys(want: &[&[u8]]) -> Vec<Vec<u8>> {
    want.iter().map(|k| k.to_vec()).collect()
}

fn recorded_screen() -> String {
    screen_of(OWNER_DIALOG, COLS, ROWS)
}

#[test]
fn handoff_screen_the_recorded_question_is_read_as_the_account_question() {
    let screen = recorded_screen();
    let Look::Ask(d) = look(marspot_peer::control::AgentKind::Claude, &screen, None) else { panic!("{screen}") };
    assert_eq!((d.ask, d.cursor, d.yes, d.press()), (Ask::Owner, 0, 2, Press::Down), "{screen}");
    assert_eq!(d.options, ["Exit Claude Code", "Change login", COPY]);
    assert!(account_question(&screen));
    assert_eq!(screen::shown(Agent::Claude, Some(&screen)), "it asks the account question");
    assert!(!box_up(OWNER_DIALOG, COLS, ROWS), "the cursor is on the question's choices");
    assert!(box_up(INPUT_BOX, COLS, ROWS), "claude's own input box, the cursor in it");
}

/// A pane that had a claude session on another account, now on kimi,
/// handed to claude P3 under `$HOME` = `home`.
pub(super) struct World {
    home: PathBuf,
    to_home: PathBuf,
    pub(super) state: StateSandbox,
}

const ACCOUNT: &str = "acct-of-p3";

fn owner_line(account: &str, session: &str) -> String {
    format!("{{\"type\":\"session-owner\",\"accountUuid\":\"{account}\",\"sessionId\":\"{session}\"}}\n")
}

impl World {
    pub(super) fn new(tag: &str) -> Self {
        let mut state = sandbox_state_dir();
        let home = crate::plugins::handoff::history::tmp(&format!("screen-{tag}"));
        state.env.set("HOME", &home);
        let to_home = home.join(".claude-profile-3");
        let login = format!("{{\"oauthAccount\": {{\"accountUuid\": \"{ACCOUNT}\", \"emailAddress\": \"owner@example.com\"}}}}");
        std::fs::create_dir_all(to_home.join("projects/-w")).unwrap();
        std::fs::write(to_home.join(".claude.json"), login).unwrap();
        let old = format!("{}{}", owner_line("acct-of-another", "u-old"), r#"{"uuid":"a","parentUuid":null,"type":"user","message":{"content":"first ask"}}"#);
        std::fs::write(to_home.join("projects/-w/u-old.jsonl"), &old).unwrap();
        let mut led = Ledger::default();
        led.set(Agent::Claude, Some(Side { id: "u-old".into(), offset: old.len() as u64 }));
        std::fs::create_dir_all(ledger::dir()).unwrap();
        led.save(&ledger::dir(), SID).unwrap();
        kimi::fixture::session(&home.join(".kimi"), kimi::fixture::ID, kimi::fixture::STOP_HOOK, None);
        Self { home, to_home, state }
    }

    fn leaving(&self) -> Leaving {
        Leaving {
            agent: Agent::Kimi,
            proc: marspot_proc::ProcId { pid: 999_991, start_us: 1 },
            shell_pid: 999_990,
            home: self.home.join(".kimi"),
            session_id: Some(kimi::fixture::ID.into()),
            cwd: Some("/w/a".into()),
            go_on: false,
            asked: false,
        }
    }

    pub(super) fn run(&self, to: Agent, starts: impl FnOnce() -> Vec<Question>, then: Then) -> DialogRan {
        let to_home = match to {
            Agent::Claude => self.to_home.clone(),
            _ => self.home.join(format!(".{}-profile-2", to.key())),
        };
        let op = switch_op(SID, self.leaving(), to, 3, to_home).expect("op builds");
        run_dialogs_at(op, CLAUDE, then, ("start_target", "first_frame"), starts)
    }

    /// Claude's copy of `u-old` for P3, written the moment the copy is confirmed.
    fn writes_copy(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.writes_copy_of(0)
    }

    /// [`Self::writes_copy`] with `pad` more bytes in the first message.
    fn writes_copy_of(&self, pad: usize) -> Arc<dyn Fn() + Send + Sync> {
        let path = self.to_home.join("projects/-w/c-new.jsonl");
        Arc::new(move || {
            let ask = format!("first ask{}", " ".repeat(pad));
            let first = format!(
                r#"{{"parentUuid":null,"type":"user","uuid":"a","message":{{"content":"{ask}"}},"sessionId":"c-new","forkedFrom":{{"sessionId":"u-old","messageUuid":"a"}}}}"#
            );
            std::fs::write(&path, format!("{}{first}\n", owner_line(ACCOUNT, "c-new"))).unwrap();
        })
    }
}

/// The question as pane 488 drew it, from its own first row on.
fn recorded_owner() -> Question {
    let screen = recorded_screen();
    let from = screen.lines().position(|r| r.contains("This session belongs")).unwrap();
    Question::recorded(&screen.lines().skip(from).collect::<Vec<_>>().join("\n"), 2, 0)
}

fn confirm(on_yes: Arc<dyn Fn() + Send + Sync>) -> Question {
    let text = "Copy this session to owner@example.com?\n\n Continuing this conversation in a new account shares its history,\n including the files that Claude read, with that account.";
    Question { on_yes: Some(on_yes), ..Question::plain(text, &["Continue", "Go Back"], 0, 1) }
}

#[test]
fn handoff_screen_the_account_question_is_answered_with_the_copy_and_the_pane_follows_it() {
    let w = World::new("copy");
    let copy = w.writes_copy();
    let ran = w.run(Agent::Claude, move || vec![recorded_owner(), confirm(copy)], Then::Ticks);
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER, ENTER]), "{:?}", ran.logs);
    assert!(!ran.refused, "claude was not exited");
    let toward = format!("account dialog toward \"{COPY}\"");
    assert_eq!(ran.logs.iter().filter(|l| l.contains(&toward)).count(), 3, "{:?}", ran.logs);
    // the handover went in once the questions were answered, and its
    // Enter after it
    assert_eq!(ran.pastes.len(), 1, "{:?}", ran.logs);
    let (before, text) = &ran.pastes[0];
    assert_eq!(*before, 5, "pasted after the five answering keys");
    assert!(text.starts_with(transcript::MARKER), "{text}");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
    // the next switch resumes the copy, read from where it ends
    let copied = std::fs::metadata(w.to_home.join("projects/-w/c-new.jsonl")).unwrap().len();
    let led = Ledger::load(&ledger::dir(), SID);
    assert_eq!(led.claude, Some(Side { id: "c-new".into(), offset: copied }));
    assert!(led.kimi.is_some(), "the side left is recorded too");
    assert_eq!(resumable(&led, Agent::Claude, &w.to_home, None).as_deref(), Some("c-new"));
    drop(w.state);
}

/// A copy whose first message is longer than one look at the new
/// transcripts reads: the handoff keeps looking until it finds the copy,
/// and the ledger names it.
#[test]
fn handoff_screen_a_copy_with_a_long_first_message_is_followed() {
    let w = World::new("copy-long");
    // one look reads 8 MB
    let copy = w.writes_copy_of(9 * 1024 * 1024);
    let ran = w.run(Agent::Claude, move || vec![recorded_owner(), confirm(copy)], Then::Ticks);
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
    let led = Ledger::load(&ledger::dir(), SID);
    assert_eq!(led.claude.map(|s| s.id).as_deref(), Some("c-new"), "{:?}", ran.logs);
    drop(w.state);
}

/// A question no rule answers, after claude or codex starts: the first
/// frame goes still on it, and nothing is pasted or entered; the run
/// ends with the pane unlocked and a note.
#[test]
fn handoff_screen_an_unknown_question_stops_the_handoff_before_the_paste() {
    for to in [Agent::Claude, Agent::Codex] {
        let w = World::new(&format!("unknown-{}", to.key()));
        let unknown = || Question { bytes: 4000, ..Question::plain("A newer build is ready\n\n Restart now to use it?", &["Restart now", "Later"], 1, 0) };
        let ran = w.run(to, move || vec![unknown()], Then::Settles);
        let Some(OpOutcome::Failed { label, err, .. }) = &ran.outcome else { panic!("{to:?}: {:?} {:?}", ran.outcome, ran.logs) };
        assert_eq!(*label, "box_before_paste", "{to:?}: {:?}", ran.logs);
        assert!(err.contains("it shows no input box") && err.contains("the handover was not typed") && err.contains("488.md"), "{err}");
        assert!(ran.keys.is_empty(), "{to:?}: {:?}", ran.keys);
        assert!(ran.pastes.is_empty(), "{to:?}: {:?}", ran.pastes);
        assert!(ran.locked, "{to:?}: under the handoff's lock");
        let freed = ran.freed.as_ref().expect("the lock came off");
        assert_eq!((freed.end, &freed.detail), (BusyEnd::Failed, err));
        drop(w.state);
    }
}

/// The account question with its choices not all read: the answerer
/// leaves it to the person, and nothing is typed into it.
#[test]
fn handoff_screen_an_account_question_left_to_the_person_gets_no_paste() {
    let w = World::new("wrapped");
    let wrapped = || {
        let q = recorded_owner();
        Question::plain(&q.text, &["Exit Claude Code", "Change login", "Copy to owner@example.com", "and continue"], 2, 0)
    };
    let ran = w.run(Agent::Claude, move || vec![wrapped()], Then::Settles);
    let Some(OpOutcome::Failed { err, .. }) = &ran.outcome else { panic!("{:?} {:?}", ran.outcome, ran.logs) };
    assert!(err.contains("which account this session continues as"), "{err}");
    assert!(ran.keys.is_empty() && ran.pastes.is_empty(), "{:?} {:?}", ran.keys, ran.pastes);
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Failed));
    let led = Ledger::load(&ledger::dir(), SID);
    assert_eq!(led.claude.map(|s| s.id).as_deref(), Some("u-old"), "no copy: the ledger keeps the session");
    drop(w.state);
}
