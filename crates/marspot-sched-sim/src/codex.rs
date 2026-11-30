//! Codex's session records (`rollout-*.jsonl`): the tokens of each
//! reply and the account readings that come with them, and which
//! account each session ran on.
//!
//! A session is put on an account two ways that share nothing: by
//! matching its replies' tokens to the shell's `used` lines (a line is
//! the sum of one pane's replies since the line before), and by the
//! paid balance its readings show, which the usage feed's wallet
//! samples name per account.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use marspot_json::Value;

/// One reply's tokens: when, input, cached input, output.
pub type Tok = (i64, u64, u64, u64);

/// One account reading a rollout gave.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub at: i64,
    pub session: String,
    pub week: Option<f64>,
    pub renews: Option<i64>,
    pub balance: Option<f64>,
    pub reached: bool,
}

#[derive(Debug, Default)]
pub struct Rollouts {
    pub tokens: BTreeMap<String, Vec<Tok>>,
    pub readings: Vec<Reading>,
    pub files: usize,
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Num(n) => Some(*n),
        Value::Str(s) => s.parse().ok(),
        _ => None,
    }
}

/// The session id at the end of a rollout's name, `rollout-<time>-<id>`;
/// none when the end is not shaped as a UUID.
pub fn session_of(p: &Path) -> Option<String> {
    let stem = p.file_stem()?.to_str()?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    let shaped = id.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() });
    shaped.then(|| id.to_string())
}

/// Rollout files under `root` (`YYYY/MM/DD/`) written at or after `from`.
pub fn files(root: &Path, from: i64) -> Vec<PathBuf> {
    let list = |d: &Path| -> Vec<PathBuf> { std::fs::read_dir(d).into_iter().flatten().filter_map(|e| e.ok()).map(|e| e.path()).collect() };
    let recent = |p: &Path| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.duration_since(UNIX_EPOCH).is_ok_and(|d| d.as_secs() as i64 >= from));
    let mut out: Vec<PathBuf> = list(root).iter().flat_map(|y| list(y)).flat_map(|m| list(&m)).flat_map(|d| list(&d)).filter(|p| p.extension().is_some_and(|e| e == "jsonl") && recent(p)).collect();
    marspot_sort::all(&mut out);
    out
}

/// The `token_count` events of `files` at or after `from`.  A rollout
/// can grow to gigabytes, so each is streamed a line at a time.
pub fn read(files: &[PathBuf], from: i64) -> Rollouts {
    let mut r = Rollouts::default();
    for p in files {
        let (Some(session), Ok(f)) = (session_of(p), std::fs::File::open(p)) else { continue };
        r.files += 1;
        let mut f = std::io::BufReader::with_capacity(1 << 20, f);
        let mut line = Vec::new();
        while std::io::BufRead::read_until(&mut f, b'\n', &mut line).is_ok_and(|n| n > 0) {
            if line.windows(13).any(|w| w == b"\"token_count\"")
                && let Ok(text) = std::str::from_utf8(&line)
            {
                token_count(text, &session, from, &mut r);
            }
            line.clear();
        }
    }
    r
}

fn token_count(line: &str, session: &str, from: i64, r: &mut Rollouts) {
    let Ok(v) = marspot_json::parse(line.trim_end()) else { return };
    let Some(at) = v.str_at("timestamp").and_then(marspot_adapters::claude::text::unix_of_iso).filter(|t| *t >= from) else { return };
    let Some(pl) = v.get("payload").filter(|p| p.str_at("type") == Some("token_count")) else { return };
    if let Some(u) = pl.at(&["info", "last_token_usage"]) {
        let n = |k: &str| u.get(k).and_then(num).unwrap_or(0.0) as u64;
        r.tokens.entry(session.to_string()).or_default().push((at, n("input_tokens"), n("cached_input_tokens"), n("output_tokens")));
    }
    if let Some(rl) = pl.get("rate_limits").filter(|x| !matches!(x, Value::Null)) {
        let prim = rl.get("primary");
        r.readings.push(Reading {
            at,
            session: session.to_string(),
            week: prim.and_then(|p| p.get("used_percent")).and_then(num),
            renews: prim.and_then(|p| p.get("resets_at")).and_then(num).map(|t| t as i64),
            balance: rl.at(&["credits", "balance"]).and_then(num),
            reached: rl.get("rate_limit_reached_type").is_some_and(|x| !matches!(x, Value::Null)),
        });
    }
}

/// One shell `used` line of a codex pane: when, pane, account, tokens.
#[derive(Clone, Debug, PartialEq)]
pub struct Used {
    pub at: i64,
    pub sid: String,
    pub acct: String,
    pub input: u64,
    pub output: u64,
}

/// Per session, the accounts its windows matched, with the times.
pub type Matched = BTreeMap<String, Vec<(i64, String)>>;

/// Each `used` line is the sum of its pane's replies since the line
/// before; a session whose replies in that span sum to the same input
/// and output is the pane's session then.
pub fn match_tokens(used: &[Used], r: &Rollouts) -> Matched {
    let mut by_sid: BTreeMap<&str, Vec<&Used>> = BTreeMap::new();
    for u in used {
        by_sid.entry(&u.sid).or_default().push(u);
    }
    let mut out = Matched::new();
    for lines in by_sid.values() {
        let mut prev: Option<i64> = None;
        for u in lines {
            let lo = prev.unwrap_or(u.at - 3600);
            prev = Some(u.at);
            if u.input == 0 && u.output == 0 {
                continue;
            }
            for (session, toks) in &r.tokens {
                let (i, o) = toks.iter().filter(|t| t.0 > lo && t.0 <= u.at).fold((0, 0), |a, t| (a.0 + t.1, a.1 + t.3));
                if (i, o) == (u.input, u.output) {
                    out.entry(session.clone()).or_default().push((u.at, u.acct.clone()));
                }
            }
        }
    }
    out
}

/// The account of `session` at `at` by the token match: the nearest
/// matched window within an hour.
pub fn acct_at(m: &Matched, session: &str, at: i64) -> Option<String> {
    m.get(session)?.iter().filter(|(t, _)| (t - at).abs() <= 3600).min_by_key(|(t, _)| (t - at).abs()).map(|(_, a)| a.clone())
}

/// The account whose wallet sample nearest in time, within six hours,
/// shows `balance` to a hundredth of a credit.
pub fn acct_by_balance(wallets: &[(i64, String, f64)], at: i64, balance: f64) -> Option<String> {
    wallets.iter().filter(|(t, _, b)| (t - at).abs() <= 6 * 3600 && (b - balance).abs() < 0.01).min_by_key(|(t, _, _)| (t - at).abs()).map(|(_, a, _)| a.clone())
}
