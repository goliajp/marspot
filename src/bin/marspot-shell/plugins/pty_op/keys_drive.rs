//! A run on the fake pane against a program whose screen answers each
//! key the run sends: the program is told the key and the screen it
//! was sent at, and redraws to what it returns, or draws nothing.

use super::*;

pub(in crate::plugins) struct KeysRan {
    pub outcome: Option<OpOutcome>,
    /// What the run sent, in order.
    pub keys: Vec<Vec<u8>>,
    pub logs: Vec<String>,
    /// The screen when the run ended.
    pub screen: String,
}

/// Run `op` on a pane showing `screen`, the program answering keys
/// with `answer`, for at most 20 s of fake time.
pub(in crate::plugins) fn run_keys(op: PtyOp, screen: &str, mut answer: impl FnMut(&[u8], &str) -> Option<String>) -> KeysRan {
    let (state, env, host) = setup();
    *state.screen.lock().unwrap() = screen.to_string();
    let mut r = OpRunner::new(op, env);
    let (mut seen, mut keys) = (0usize, Vec::new());
    for _ in 0..(20_000 / 16) {
        if *host.ended.lock().unwrap() {
            break;
        }
        let sent: Vec<Vec<u8>> = state.sent.lock().unwrap()[seen..].to_vec();
        seen += sent.len();
        for k in sent {
            let now = state.screen.lock().unwrap().clone();
            if let Some(next) = answer(&k, &now) {
                *state.screen.lock().unwrap() = next;
                *state.out_len.lock().unwrap() += 300;
            }
            keys.push(k);
        }
        r.on_tick(&host);
        advance(&state, 16);
    }
    PaneSession::on_end(&mut r, &host, crate::plugins::EndReason::PluginRequested);
    let logs = host.logs.lock().unwrap().clone();
    let screen = state.screen.lock().unwrap().clone();
    KeysRan { outcome: r.finished.clone(), keys, logs, screen }
}
