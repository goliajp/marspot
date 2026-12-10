//! `pane-flags.tsv`: one line per pane and agent,
//! `sid<TAB>agent<TAB>given|seen<TAB>flag<TAB>value...`, and after it,
//! when marspot's latest start of that agent left flags out for a file
//! that was gone, `sid<TAB>agent<TAB>left<TAB>flag<TAB>value...`, and
//! when the argv named a mode `launch_mode.rs` carries,
//! `sid<TAB>agent<TAB>perm<TAB>flag<TAB>value...`; the row's own line
//! then holds the other flags, maybe none.
//!
//! A claude row with a mode also has `sid<TAB>claude<TAB>mode<TAB>default`
//! before its `perm` line.  That is all a shell from before `perm` lines
//! reads of it, and the only mode such a shell can start claude in: it
//! never asks less than any mode but plan, where leaving the flag out
//! would give the settings' default mode.  The `perm` line is left out
//! when it says the same.
//!
//! Each word has `\`, tab, newline and return escaped.  A line that does
//! not read is skipped, so a shell from before `left`, `mode` or `perm`
//! lines reads the rest.

use super::{Agent, ROWS_CAP, Row, Source, allow, kind, mode};

fn agent_of(key: &str) -> Option<Agent> {
    [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Kimi].into_iter().find(|a| a.key() == key)
}

fn escape(w: &str) -> String {
    let mut s = String::with_capacity(w.len());
    for ch in w.chars() {
        match ch {
            '\\' => s.push_str("\\\\"),
            '\t' => s.push_str("\\t"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            c => s.push(c),
        }
    }
    s
}

fn unescape(w: &str) -> String {
    let mut s = String::with_capacity(w.len());
    let mut it = w.chars();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            s.push(ch);
            continue;
        }
        match it.next() {
            Some('t') => s.push('\t'),
            Some('n') => s.push('\n'),
            Some('r') => s.push('\r'),
            Some(c) => s.push(c),
            None => s.push('\\'),
        }
    }
    s
}

fn line(s: &mut String, r: &Row, source: &str, words: &[String]) {
    s.push_str(&format!("{}\t{}\t{source}", r.sid, r.agent.key()));
    for w in words {
        s.push('\t');
        s.push_str(&escape(w));
    }
    s.push('\n');
}

pub(crate) fn encode(rows: &[Row]) -> String {
    let mut s = String::new();
    for r in rows {
        let (main, perm) = mode::split(&r.words);
        line(&mut s, r, if r.source == Source::Given { "given" } else { "seen" }, &main);
        if !r.left_out.is_empty() {
            line(&mut s, r, "left", &r.left_out);
        }
        if perm.is_empty() {
            continue;
        }
        let older = [mode::FLAG.to_string(), mode::DEFAULT.to_string()];
        if r.agent == Agent::Claude {
            line(&mut s, r, "mode", &older[1..]);
        }
        if !(r.agent == Agent::Claude && perm == older) {
            line(&mut s, r, "perm", &perm);
        }
    }
    s
}

/// `words` without the pairs of `left`, each taken out once.
pub(crate) fn minus(words: &[String], left: &[String]) -> Vec<String> {
    let mut out: Vec<String> = words.to_vec();
    for pair in left.chunks(2) {
        if let Some(i) = (0..out.len() / 2).map(|i| i * 2).find(|&i| out[i..i + 2] == *pair) {
            out.drain(i..i + 2);
        }
    }
    out
}

/// The rows of `text`; of two rows for one pane and agent, the later.
pub(crate) fn decode(text: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let (Some(Ok(sid)), Some(agent), Some(source)) = (f.first().map(|s| s.parse::<u64>()), f.get(1).and_then(|a| agent_of(a)), f.get(2)) else {
            continue;
        };
        let words: Vec<String> = f[3..].iter().map(|w| unescape(w)).collect();
        let source = match *source {
            "given" => Source::Given,
            "seen" => Source::Seen,
            "left" => {
                // only pairs the row above holds, taken out of it whole
                if let Some(r) = rows.iter_mut().rev().find(|r| r.sid == sid && r.agent == agent)
                    && words.len().is_multiple_of(2)
                    && minus(&r.words, &words).len() + words.len() == r.words.len()
                {
                    r.left_out = words;
                }
                continue;
            }
            "mode" => {
                // auto never reads back
                if agent == Agent::Claude
                    && words == [mode::DEFAULT]
                    && let Some(r) = rows.iter_mut().rev().find(|r| r.sid == sid && r.agent == agent)
                {
                    r.words = mode::with(mode::split(&r.words).0, vec![mode::FLAG.to_string(), mode::DEFAULT.to_string()]);
                }
                continue;
            }
            "perm" => {
                // only what an argv of these words would carry: auto, an
                // unknown mode or a stray flag never reads back
                if !words.is_empty()
                    && mode::permission(agent, &words) == words
                    && let Some(r) = rows.iter_mut().rev().find(|r| r.sid == sid && r.agent == agent)
                {
                    r.words = mode::with(mode::split(&r.words).0, words);
                }
                continue;
            }
            _ => continue,
        };
        // what reads back is only what would be kept from it now; no
        // flags only with a mode line after it
        if allow::carried(kind(agent), &words) != words {
            continue;
        }
        rows.retain(|r| !(r.sid == sid && r.agent == agent));
        rows.push(Row { sid, agent, source, words, left_out: Vec::new() });
    }
    rows.retain(|r| !r.words.is_empty());
    let over = rows.len().saturating_sub(ROWS_CAP);
    rows.drain(..over);
    rows
}
