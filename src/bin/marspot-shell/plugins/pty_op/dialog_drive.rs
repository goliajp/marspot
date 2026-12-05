//! A resume script run on the fake pane against a program that may
//! open on dialogs: each is a question over choices with the cursor on
//! the first, moved by the arrow keys the run sends; Enter on its yes
//! goes on to the next, Enter anywhere else ends the program.  Past the
//! last one the program paints its conversation and goes still.

use super::*;
use crate::plugins::pty_op::busy;

/// One question the program asks before its conversation.
#[derive(Clone)]
pub(in crate::plugins) struct Question {
    pub text: String,
    pub options: Vec<String>,
    pub yes: usize,
    /// The arrow keys do not move its cursor (it redraws all the same).
    pub stuck: bool,
    /// No key draws anything: the program takes none of them.
    pub deaf: bool,
    /// Entered on its yes, it is drawn once more and stays up this many
    /// ms before it goes (`u64::MAX`: it never goes).
    pub linger: Option<u64>,
}

impl Question {
    fn screen(&self, cursor: usize) -> String {
        let rows: Vec<String> = self
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| format!(" {} {o}", if i == cursor { '❯' } else { ' ' }))
            .collect();
        format!("{}\n\n{}\n\n Enter to confirm · Esc to cancel\n", self.text, rows.join("\n"))
    }
}

pub(in crate::plugins) struct DialogRan {
    pub outcome: Option<OpOutcome>,
    pub logs: Vec<String>,
    /// What the run sent once the program was up.
    pub keys: Vec<Vec<u8>>,
    /// Questions still open when the run ended.
    pub open: usize,
    /// The program ended on a no.
    pub refused: bool,
    /// The pane was declared busy (its input dropped) at some point.
    pub locked: bool,
    /// What the pane was last told when its lock came off.
    pub freed: Option<marspot::shell_proto::PaneFree>,
    /// Ms from the start to the end of the run, or to the last tick,
    /// and to the last key the run sent once the program was up.
    pub ended_ms: u64,
    pub last_key_ms: Option<u64>,
}

/// Run `op`; once the line named `resume` is sent, `program` comes up
/// and asks what `starts` returns, called at that moment: the program
/// reads its config when it starts.
pub(in crate::plugins) fn run_dialogs(op: PtyOp, program: i32, starts: impl FnOnce() -> Vec<Question>) -> DialogRan {
    let resume = op.index_of("resume").expect("the script types a resume line");
    let drawing_from = op.index_of("await_tui_ready").expect("the script waits for the program to take the terminal");
    let (state, env, host) = setup();
    let mut r = OpRunner::new(op, env);
    let mut starts = Some(starts);
    let (mut asks, mut cursor, mut seen_keys) = (Vec::new(), 0usize, 0usize);
    let (mut keys, mut drawn, mut refused) = (Vec::new(), 0u64, false);
    let mut repaint: u64 = 0;
    let (mut locked, mut freed) = (false, None);
    let (mut ms, mut gone_at, mut last_key_ms) = (0u64, None::<u64>, None);
    for _ in 0..(120_000 / 16) {
        if *host.ended.lock().unwrap() {
            break;
        }
        if gone_at.is_some_and(|t| ms >= t) {
            asks.remove(0);
            (cursor, gone_at, repaint) = (0, None, 1);
        }
        r.wake(&host, "focus");
        let mut grow = 0u64;
        if r.op.steps.get(r.at).is_some_and(|s| s.label == "fresh_prompt") && drawn == 0 {
            grow = 40;
        }
        if r.at > resume && !refused && let Some(f) = starts.take() {
            state.present.lock().unwrap().push(program);
            state.alive.lock().unwrap().push(program);
            asks = f();
            seen_keys = state.sent.lock().unwrap().len();
            repaint = 1;
        }
        let sent: Vec<Vec<u8>> = {
            let all = state.sent.lock().unwrap();
            all[seen_keys.min(all.len())..].to_vec()
        };
        seen_keys += sent.len();
        for k in sent {
            if starts.is_some() || refused {
                break;
            }
            keys.push(k.clone());
            last_key_ms = Some(ms);
            let Some(q) = asks.first() else { continue };
            if q.deaf || gone_at.is_some() {
                continue;
            }
            match k.as_slice() {
                b"\x1b[B" | b"\x1b[A" if q.stuck => {}
                b"\x1b[B" => cursor = (cursor + 1).min(q.options.len() - 1),
                b"\x1b[A" => cursor = cursor.saturating_sub(1),
                b"\r" if cursor == q.yes && q.linger.is_some() => {
                    gone_at = q.linger.map(|l| ms.saturating_add(l));
                }
                b"\r" if cursor == q.yes => {
                    asks.remove(0);
                    cursor = 0;
                }
                b"\r" => refused = true,
                _ => continue,
            }
            repaint = 1;
        }
        // it draws once the run is waiting for it to, as a real start
        // takes longer than the ticks before that
        if starts.is_none() && !refused && r.at >= drawing_from {
            match asks.first() {
                Some(q) if repaint > 0 => {
                    let screen = q.screen(cursor);
                    *state.replayed.lock().unwrap() = Some(screen);
                    // a whole dialog, under the first-frame floor
                    grow += 1800;
                    repaint = 0;
                }
                None if repaint < 100 => {
                    *state.replayed.lock().unwrap() = Some("conversation\n".into());
                    grow += 400;
                    repaint += 1;
                }
                _ => {}
            }
        }
        drawn += grow;
        *state.out_len.lock().unwrap() += grow;
        r.on_tick(&host);
        for (_, d) in busy::take().into_iter().filter(|(sid, _)| *sid == 1) {
            match d {
                busy::BusyDecl::Busy(_) => locked = true,
                busy::BusyDecl::Free(f) => freed = Some(f),
            }
        }
        advance(&state, 16);
        ms += 16;
    }
    // the host's teardown, which takes the lock off
    PaneSession::on_end(&mut r, &host, crate::plugins::EndReason::PluginRequested);
    for (_, d) in busy::take().into_iter().filter(|(sid, _)| *sid == 1) {
        if let busy::BusyDecl::Free(f) = d {
            freed = Some(f);
        }
    }
    let logs = host.logs.lock().unwrap().clone();
    DialogRan { outcome: r.finished.clone(), logs, keys, open: asks.len(), refused, locked, freed, ended_ms: ms, last_key_ms }
}
