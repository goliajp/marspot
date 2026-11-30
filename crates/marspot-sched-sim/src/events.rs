//! The shell's event logs, Claude's and Codex's, as trace lines.
//!
//! Each kind keeps only the keys listed for it; a working directory
//! becomes a project number; `used` lines are summed into five-minute
//! cells (of the replies' own times when the line names its `cell`) and
//! priced in points with the shell's own table; renewals are
//! read off the jumps of each account's `week_renews` and
//! `fable_renews`.

use std::collections::BTreeMap;
use std::path::Path;

use marspot_agent::types::Tokens;

use crate::projects::Projects;
use crate::words::{Line, Trace, get, ratio, unword};

/// One line of an event log: `at agent sid kind profile class detail`.
pub struct Event<'a> {
    pub at: i64,
    pub agent: &'a str,
    pub sid: &'a str,
    pub kind: &'a str,
    pub profile: &'a str,
    pub class: &'a str,
    pub detail: &'a str,
}

pub fn parse(line: &str) -> Option<Event<'_>> {
    let mut f = line.splitn(7, '\t');
    Some(Event { at: f.next()?.parse().ok()?, agent: f.next()?, sid: f.next()?, kind: f.next()?, profile: f.next()?, class: f.next()?, detail: f.next().unwrap_or("") })
}

/// A cell of use is this long, seconds.
pub const CELL: i64 = 300;

/// Use per (agent, pane, account, class or model, cell start): Claude's
/// points, Codex's tokens in, cached and out.
pub type Cells = BTreeMap<(String, String, String, String, i64), [f64; 3]>;

/// Points a Claude `used` line counts, and its class; None for a line
/// that does not parse.
pub fn claude_points(detail: &str) -> Option<(f64, &'static str)> {
    let model = get(detail, "model")?;
    let n = |k: &str| get(detail, k).and_then(|v| v.parse::<u64>().ok());
    let t = Tokens { input: n("in")?, cache_5m: n("cc5m")?, cache_1h: n("cc1h")?, cache_read: n("cr")?, output: n("out")? };
    let class = if marspot_agent::prices::restricted(model) { "fable" } else { "other" };
    Some((marspot_agent::prices::weeks(model, &t) * 100.0, class))
}

/// The account a line is on, `P<n>`, or none.
fn acct(profile: &str) -> String {
    if profile == "-" { String::new() } else { format!("P{profile}") }
}

/// What the event logs say, folded on the way.
#[derive(Default)]
pub struct Fold {
    pub cells: Cells,
    /// Per account: the last `week_renews` and `fable_renews` read.
    renews: BTreeMap<String, (i64, i64)>,
}

impl Fold {
    /// Every line of one day file onto `trace`.
    pub fn file(&mut self, path: &Path, projects: &mut Projects, trace: &mut Trace) {
        let Ok(text) = std::fs::read_to_string(path) else { return };
        for e in text.lines().filter_map(parse) {
            self.event(&e, projects, trace);
        }
    }

    pub fn event(&mut self, e: &Event<'_>, projects: &mut Projects, trace: &mut Trace) {
        let base = |kind: &'static str| Line::new(e.at, kind).kv("agent", e.agent).kv("sid", e.sid).kv("acct", acct(e.profile));
        let line = match e.kind {
            "bound" | "placed" => {
                let proj = get(e.detail, "cwd").map(|c| projects.id(&unword(c)));
                let from = e.detail.strip_prefix("from P").and_then(|r| r.split(' ').next()).map(|p| format!("P{p}"));
                let ended = e.kind == "bound" && e.profile == "-";
                let l = base("pane").kv("class", e.class).kv("session", get(e.detail, "session").unwrap_or(""));
                let l = l.kv("proj", proj.unwrap_or_default()).kv("from", from.unwrap_or_default());
                if ended { l.kv("end", "1") } else if e.kind == "placed" { l.kv("placed", "1") } else { l }
            }
            "session" => base("pane").kv("session", get(e.detail, "session").unwrap_or("")),
            "busy" | "rest" => base("turn").kv("state", e.kind),
            "used" => return self.used(e),
            "reading" => {
                self.renewals(e, trace);
                base("read").keep(e.detail, &["week", "fable", "week_renews", "fable_renews", "open", "measured_at"])
            }
            "boundary" => base("boundary").keep(e.detail, &["tasks", "oldest_s", "helpers", "child", "timer", "user", "focus", "tokens"]),
            "attend" => base("attend").keep(e.detail, &["hour", "keys", "focus_s"]),
            "moved" => base("move").kv("by", "rule").keep(e.detail, &["from", "why"]),
            "switch" => base("move").kv("by", "exec").keep(e.detail, &["to"]),
            "refused" => base("refused").kv("src", "log").keep(e.detail, &["at", "how"]),
            "switch_cost" => base("switch_cost").keep(e.detail, &["ctx", "rw", "rw1h", "regen"]).kv("hit", ratio(get(e.detail, "hit").unwrap_or(""))),
            "compacted" => base("compacted").keep(e.detail, &["before", "after", "trigger"]),
            // the shell's count of lines a day's budget kept out of the log
            "dropped" => base("dropped").keep(e.detail, &["kind", "lines", "bytes"]),
            "expiry" => base("expiry").keep(e.detail, &["why", "week_left", "fable_lapsed", "plain_in_phi"]),
            _ => return,
        };
        trace.add(line);
    }

    fn used(&mut self, e: &Event<'_>) {
        // a newer line names the cell of its replies' own times; an older
        // one is put in the cell it was written in
        let at = get(e.detail, "cell").and_then(|v| v.parse::<i64>().ok()).unwrap_or(e.at);
        let cell = at - at.rem_euclid(CELL);
        let n = |k: &str| get(e.detail, k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let (add, class) = if e.agent == "claude" {
            match claude_points(e.detail) {
                Some((pts, class)) => ([pts, 0.0, 0.0], class.to_string()),
                None => return,
            }
        } else {
            // codex use is kept as tokens: its price is the codex plugin's
            ([n("in"), n("cached"), n("out")], get(e.detail, "model").unwrap_or("-").to_string())
        };
        let c = self.cells.entry((e.agent.to_string(), e.sid.to_string(), acct(e.profile), class, cell)).or_default();
        for (x, a) in c.iter_mut().zip(add) {
            *x += a;
        }
    }

    /// `acct` at an account's first reading; `renew` when a renewal time
    /// moves on by more than an hour: the old time was a renewal.
    fn renewals(&mut self, e: &Event<'_>, trace: &mut Trace) {
        let n = |k: &str| get(e.detail, k).and_then(|v| v.parse::<i64>().ok());
        let (Some(w), Some(f)) = (n("week_renews"), n("fable_renews")) else { return };
        let a = acct(e.profile);
        match self.renews.insert(a.clone(), (w, f)) {
            None => trace.add(Line::new(e.at, "acct").kv("agent", e.agent).kv("acct", &a).kv("week_renews", w.to_string()).kv("fable_renews", f.to_string())),
            Some((pw, pf)) => {
                for (kind, was, now) in [("week", pw, w), ("fable", pf, f)] {
                    if now > was + 3600 {
                        trace.add(Line::new(was.min(e.at), "renew").kv("agent", e.agent).kv("acct", &a).kv("kind", kind).kv("seen_at", e.at.to_string()));
                    }
                }
            }
        }
    }

    /// The use cells as trace lines; Codex cells carry no points.
    pub fn flush(&mut self, trace: &mut Trace) {
        for ((agent, sid, acct, class, cell), v) in std::mem::take(&mut self.cells) {
            let l = Line::new(cell, "use").kv("agent", &agent).kv("sid", &sid).kv("acct", &acct);
            trace.add(match agent.as_str() {
                "claude" => l.kv("class", class).kv("pts", format!("{:.4}", v[0])),
                _ => l.kv("model", class).kv("in", format!("{}", v[0])).kv("cached", format!("{}", v[1])).kv("out", format!("{}", v[2])),
            });
        }
    }
}
