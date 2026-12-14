//! A resume script run on the fake pane against a program that may
//! open on dialogs: each is a question over choices with the cursor on
//! the one it starts on, moved by the arrow keys the run sends; Enter on its yes
//! goes on to the next, Enter anywhere else ends the program.  Past the
//! last one the program paints its conversation and goes still, or
//! keeps drawing a little with its input box up.

use std::collections::VecDeque;

use super::*;
use crate::plugins::pty_op::busy;

/// One question the program asks before its conversation.
#[derive(Clone)]
pub(in crate::plugins) struct Question {
    pub text: String,
    pub options: Vec<String>,
    pub yes: usize,
    /// The choice its cursor starts on.
    pub cursor: usize,
    /// The arrow keys do not move its cursor (it redraws all the same).
    pub stuck: bool,
    /// No key draws anything: the program takes none of them.
    pub deaf: bool,
    /// Entered on its yes, it is drawn once more and stays up this many
    /// ms before it goes (`u64::MAX`: it never goes).
    pub linger: Option<u64>,
    /// Bytes one drawing of it takes.
    pub bytes: u64,
    /// Ms between a key reaching the program and what it draws for it.
    pub takes: u64,
    /// After a key reaches it, it rewrites its status line in place:
    /// at each of these ms after the key, this many bytes, the screen as
    /// it was.
    pub status: Vec<(u64, u64)>,
    /// Ms from the program coming up to its first drawing of this, the
    /// first question; until then it has written only a few bytes
    /// setting up the screen.
    pub appears: u64,
    /// Ms an Enter on its yes is taken after, the program silent until
    /// then (`0`: as `takes` says).
    pub yes_takes: u64,
    /// What the program does the moment an Enter on its yes reaches it,
    /// before it draws anything.
    pub on_yes: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// The rows drawn under its choices, as recorded (`None`: a blank
    /// row, then the confirm line).
    pub foot: Option<String>,
}

impl Question {
    /// `text` over `options`, the cursor on `cursor`, drawn and taken
    /// at once.
    pub(in crate::plugins) fn plain(text: &str, options: &[&str], yes: usize, cursor: usize) -> Self {
        Question {
            text: text.to_string(),
            options: options.iter().map(|o| o.to_string()).collect(),
            yes,
            cursor,
            stuck: false,
            deaf: false,
            linger: None,
            bytes: 1800,
            takes: 0,
            status: Vec::new(),
            appears: 0,
            yes_takes: 0,
            on_yes: None,
            foot: None,
        }
    }

    /// `screen`, a recorded dialog, as the fake program draws it: the
    /// rows above its choices, the choices, and the rows under them as
    /// recorded; the cursor starts on choice `cursor`.
    pub(in crate::plugins) fn recorded(screen: &str, yes: usize, cursor: usize) -> Self {
        let rows: Vec<&str> = screen.lines().collect();
        let at = rows.iter().position(|r| r.contains('❯')).unwrap();
        let start = rows[..at].iter().rposition(|r| r.trim().is_empty()).unwrap() + 1;
        let ends = |r: &&str| r.trim().is_empty() || r.trim_start().starts_with("enter to confirm");
        let end = start + rows[start..].iter().position(ends).unwrap();
        let options: Vec<&str> = rows[start..end].iter().map(|r| r.trim().trim_start_matches('❯').trim()).collect();
        let foot = rows[end..].iter().map(|r| format!("{r}\n")).collect();
        Question { foot: Some(foot), ..Self::plain(&rows[..start - 1].join("\n"), &options, yes, cursor) }
    }

    fn screen(&self, cursor: usize) -> String {
        let rows: Vec<String> = self
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| format!(" {} {o}", if i == cursor { '❯' } else { ' ' }))
            .collect();
        let foot = self.foot.as_deref().unwrap_or("\n Enter to confirm · Esc to cancel\n");
        format!("{}\n\n{}\n{foot}", self.text, rows.join("\n"))
    }
}

/// What the program does once past its questions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::plugins) enum Then {
    /// Paints its conversation and goes still.
    Settles,
    /// Its input box up, it writes a few bytes every tick and never
    /// goes still: a spinner.
    Ticks,
    /// Draws these bytes, recorded on a pane of this size, and goes still.
    Shows(&'static [u8], u16, u16),
    /// Its input box up, it goes still; once something is pasted it asks
    /// [`ON_PASTE`].
    AsksOnPaste,
}

/// What a program that asks once something is pasted asks.
const ON_PASTE: (&str, &[&str]) = ("Run the hook this message set off?", &["Yes", "No"]);

const WITH_BOX: &str = "conversation\n────────────\n❯ \n────────────\n ✻ Working…\n";

pub(in crate::plugins) struct DialogRan {
    pub outcome: Option<OpOutcome>,
    pub logs: Vec<String>,
    /// What the run sent once the program was up.
    pub keys: Vec<Vec<u8>>,
    /// Questions still open when the run ended.
    pub open: usize,
    /// The program ended on a no.
    pub refused: bool,
    /// What the run pasted, each with how many keys had gone in before it.
    pub pastes: Vec<(usize, String)>,
    /// The pane was declared busy (its input dropped) at some point.
    pub locked: bool,
    /// What the pane was last told when its lock came off.
    pub freed: Option<marspot::shell_proto::PaneFree>,
    /// Ms from the start to the end of the run, or to the last tick,
    /// and to the last key the run sent once the program was up.
    pub ended_ms: u64,
    pub last_key_ms: Option<u64>,
}

struct Program {
    asks: Vec<Question>,
    cursor: usize,
    repaint: u64,
    refused: bool,
    gone_at: Option<u64>,
    /// Keys on their way in, with the ms each is taken at.
    inbox: VecDeque<(u64, Vec<u8>)>,
    /// Status line rewrites due: the ms each is written at, its bytes.
    status_at: VecDeque<(u64, u64)>,
    /// The ms its first question is first drawn at, and the bytes it
    /// writes setting up the screen before then.
    shows_at: u64,
    setup: u64,
    then: Then,
}

impl Program {
    fn arrive(&mut self, k: Vec<u8>, ms: u64) {
        let mut takes = self.asks.first().map_or(0, |q| q.takes);
        if let Some(q) = self.asks.first() {
            self.status_at = q.status.iter().map(|&(after, bytes)| (ms + after, bytes)).collect();
            if k == b"\r" && self.cursor == q.yes && !q.deaf {
                if let Some(f) = &q.on_yes {
                    f();
                }
                takes = if q.yes_takes > 0 { q.yes_takes } else { takes };
            }
        }
        self.inbox.push_back((ms + takes, k));
        self.take_due(ms);
    }

    fn take_due(&mut self, ms: u64) {
        while let Some((_, k)) = self.inbox.pop_front_if(|(t, _)| *t <= ms) {
            self.take(&k, ms);
        }
    }

    fn take(&mut self, k: &[u8], ms: u64) {
        let Some(q) = self.asks.first().filter(|q| !q.deaf && !self.refused && self.gone_at.is_none()) else { return };
        match k {
            b"\x1b[B" | b"\x1b[A" if q.stuck => {}
            b"\x1b[B" => self.cursor = (self.cursor + 1).min(q.options.len() - 1),
            b"\x1b[A" => self.cursor = self.cursor.saturating_sub(1),
            b"\r" if self.cursor == q.yes && q.linger.is_some() => {
                self.gone_at = q.linger.map(|l| ms.saturating_add(l));
            }
            b"\r" if self.cursor == q.yes => {
                self.asks.remove(0);
                self.cursor = self.asks.first().map_or(0, |q| q.cursor);
            }
            b"\r" => self.refused = true,
            _ => return,
        }
        self.repaint = 1;
    }

    /// A question entered on its yes goes once it has lingered.
    fn goes(&mut self, ms: u64) {
        if self.gone_at.is_some_and(|t| ms >= t) {
            self.asks.remove(0);
            (self.cursor, self.gone_at, self.repaint) = (self.asks.first().map_or(0, |q| q.cursor), None, 1);
        }
    }

    /// The bytes of the status line rewrites due by `ms`.
    fn status(&mut self, ms: u64) -> u64 {
        let mut n = 0;
        while let Some((_, bytes)) = self.status_at.pop_front_if(|(t, _)| *t <= ms) {
            n += bytes;
        }
        n
    }

    /// Draw what is due onto the pane's screen; the bytes it took.
    fn draw(&mut self, state: &FakeState) -> u64 {
        let screen = &state.replayed;
        match (self.asks.first(), self.then) {
            (Some(q), _) if self.repaint > 0 => {
                state.draws(None);
                *screen.lock().unwrap() = Some(q.screen(self.cursor));
                self.repaint = 0;
                q.bytes
            }
            (Some(_), _) => 0,
            (None, Then::Ticks) => {
                *screen.lock().unwrap() = Some(WITH_BOX.into());
                40
            }
            (None, Then::Shows(bytes, cols, rows)) if self.repaint > 0 => {
                state.draws(Some((bytes, cols, rows)));
                self.repaint = 0;
                bytes.len() as u64
            }
            (None, Then::AsksOnPaste) if self.repaint > 0 => {
                *screen.lock().unwrap() = Some(WITH_BOX.into());
                self.repaint = 0;
                40
            }
            (None, Then::Shows(..) | Then::AsksOnPaste) => 0,
            (None, _) if self.repaint < 100 => {
                *screen.lock().unwrap() = Some("conversation\n".into());
                self.repaint += 1;
                400
            }
            (None, _) => 0,
        }
    }
}

/// Run `op`; once the line named `resume` is sent, `program` comes up
/// and asks what `starts` returns, called at that moment: the program
/// reads its config when it starts.
pub(in crate::plugins) fn run_dialogs(op: PtyOp, program: i32, starts: impl FnOnce() -> Vec<Question>) -> DialogRan {
    run_dialogs_then(op, program, Then::Settles, starts)
}

/// [`run_dialogs`] with what the program does past its questions.
pub(in crate::plugins) fn run_dialogs_then(
    op: PtyOp,
    program: i32,
    then: Then,
    starts: impl FnOnce() -> Vec<Question>,
) -> DialogRan {
    run_dialogs_at(op, program, then, ("resume", "await_tui_ready"), starts)
}

/// [`run_dialogs_then`] for a script whose line is the step named
/// `line` and whose program draws from the step named `drawing`.
pub(in crate::plugins) fn run_dialogs_at(
    op: PtyOp,
    program: i32,
    then: Then,
    (line, drawing): (&str, &str),
    starts: impl FnOnce() -> Vec<Question>,
) -> DialogRan {
    let resume = op.index_of(line).expect("the script types a line");
    let drawing_from = op.index_of(drawing).expect("the script waits for the program to draw");
    let (state, env, host) = setup();
    let mut r = OpRunner::new(op, env);
    let mut starts = Some(starts);
    let mut p = Program { asks: Vec::new(), cursor: 0, repaint: 0, refused: false, gone_at: None, inbox: VecDeque::new(), status_at: VecDeque::new(), shows_at: 0, setup: 0, then };
    let (mut seen_keys, mut keys, mut drawn) = (0usize, Vec::new(), 0u64);
    let (mut locked, mut freed) = (false, None);
    let (mut ms, mut last_key_ms) = (0u64, None);
    let mut pastes = Vec::new();
    for _ in 0..(120_000 / 16) {
        if *host.ended.lock().unwrap() {
            break;
        }
        p.goes(ms);
        r.wake(&host, "focus");
        let mut grow = 0u64;
        if r.op.steps.get(r.at).is_some_and(|s| s.label == "fresh_prompt") && drawn == 0 {
            grow = 40;
        }
        if r.at > resume && !p.refused && let Some(f) = starts.take() {
            state.present.lock().unwrap().push(program);
            state.alive.lock().unwrap().push(program);
            p.asks = f();
            p.cursor = p.asks.first().map_or(0, |q| q.cursor);
            let appears = p.asks.first().map_or(0, |q| q.appears);
            (p.shows_at, p.setup) = (ms + appears, if appears > 0 { 30 } else { 0 });
            seen_keys = state.sent.lock().unwrap().len();
            p.repaint = 1;
        }
        let sent: Vec<Vec<u8>> = {
            let all = state.sent.lock().unwrap();
            all[seen_keys.min(all.len())..].to_vec()
        };
        seen_keys += sent.len();
        for k in sent.into_iter().take_while(|_| starts.is_none()) {
            if p.refused {
                break;
            }
            keys.push(k.clone());
            last_key_ms = Some(ms);
            p.arrive(k, ms);
        }
        p.take_due(ms);
        let pasted = state.pasted.lock().unwrap().clone();
        pastes.extend(pasted.into_iter().skip(pastes.len()).map(|t| (keys.len(), t)));
        if p.then == Then::AsksOnPaste && !pastes.is_empty() && p.asks.is_empty() {
            p.asks.push(Question::plain(ON_PASTE.0, ON_PASTE.1, 1, 0));
            (p.then, p.repaint) = (Then::Settles, 1);
        }
        // work on another thread takes real time
        if r.op.steps.get(r.at).is_some_and(|s| matches!(s.kind, StepKind::AwaitJob(_))) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // it draws once the run is waiting for it to, as a real start
        // takes longer than the ticks before that
        if starts.is_none() && !p.refused && r.at >= drawing_from {
            grow += match ms >= p.shows_at {
                true => p.draw(&state) + p.status(ms),
                false => std::mem::take(&mut p.setup),
            };
        }
        drawn += grow;
        *state.out_len.lock().unwrap() += grow;
        r.on_tick(&host);
        took_busy(&mut locked, &mut freed);
        advance(&state, 16);
        ms += 16;
    }
    // the host's teardown, which takes the lock off
    PaneSession::on_end(&mut r, &host, crate::plugins::EndReason::PluginRequested);
    took_busy(&mut locked, &mut freed);
    let logs = host.logs.lock().unwrap().clone();
    let (open, refused) = (p.asks.len(), p.refused);
    DialogRan { outcome: r.finished.clone(), logs, keys, open, refused, pastes, locked, freed, ended_ms: ms, last_key_ms }
}

fn took_busy(locked: &mut bool, freed: &mut Option<marspot::shell_proto::PaneFree>) {
    for (_, d) in busy::take().into_iter().filter(|(sid, _)| *sid == 1) {
        match d {
            busy::BusyDecl::Busy(_) => *locked = true,
            busy::BusyDecl::Free(f) => *freed = Some(f),
        }
    }
}
