//! A resume script run on the fake pane against a program that may
//! open on dialogs: each is a question over choices with the cursor on
//! the first, moved by the arrow keys the run sends; Enter on its yes
//! goes on to the next, Enter anywhere else ends the program.  Past the
//! last one the program paints its conversation and goes still.

use super::*;

/// One question the program asks before its conversation.
#[derive(Clone)]
pub(in crate::plugins) struct Question {
    pub text: String,
    pub options: Vec<String>,
    pub yes: usize,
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
    for _ in 0..(120_000 / 16) {
        if *host.ended.lock().unwrap() {
            break;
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
            let Some(q) = asks.first() else { continue };
            match k.as_slice() {
                b"\x1b[B" => cursor = (cursor + 1).min(q.options.len() - 1),
                b"\x1b[A" => cursor = cursor.saturating_sub(1),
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
        advance(&state, 16);
    }
    let logs = host.logs.lock().unwrap().clone();
    DialogRan { outcome: r.finished.clone(), logs, keys, open: asks.len(), refused }
}
