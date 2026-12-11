//! The shell's event logs, Claude's and Codex's, as trace lines.
//!
//! Each kind keeps only the keys listed for it; a working directory
//! becomes a project number; `used` lines are summed into five-minute
//! cells (of the replies' own times when the line names its `cell`) and
//! priced in points with the shell's own table; renewals are
//! read off the jumps of each account's `week_renews` and
//! `fable_renews`.  A renewal the feed did not name is in the log as a
//! week from its row, and in the trace as `-` (`named`).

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

const WEEK: i64 = 7 * 86_400;
/// A scan this near the renewal last named is the one that met it, seconds.
const MET: i64 = 2;

/// The renewal `t` of a row written at `at`, `was` the one last named:
/// none where it is a week from the row to the second, as the shell
/// writes one the feed omits, unless the window did renew at the row.
fn named(at: i64, t: i64, was: Option<i64>) -> Option<i64> {
    (t != at + WEEK || was.is_some_and(|w| (at - w).abs() <= MET)).then_some(t)
}

/// The account a line is on, `P<n>`, or none.
fn acct(profile: &str) -> String {
    if profile == "-" { String::new() } else { format!("P{profile}") }
}

/// What the event logs say, folded on the way.
#[derive(Default)]
pub struct Fold {
    pub cells: Cells,
    /// Per account: the last `week_renews` and `fable_renews` named.
    renews: BTreeMap<String, [Option<i64>; 2]>,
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
                let [w, f] = self.renewals(e, trace).map(|t| t.map_or_else(|| "-".to_string(), |t| t.to_string()));
                base("read").keep(e.detail, &["week", "fable"]).kv("week_renews", w).kv("fable_renews", f).keep(e.detail, &["open", "five", "five_renews", "measured_at"])
            }
            "boundary" => base("boundary").keep(e.detail, &["tasks", "oldest_s", "helpers", "child", "timer", "user", "focus", "tokens", "shells", "agents", "agent_tokens"]),
            "attend" => base("attend").keep(e.detail, &["hour", "keys", "focus_s"]),
            // a failed switch's pane put back where it came from: a move, chosen by no rule
            "moved" if get(e.detail, "why") == Some("relaunch") => base("move").kv("by", "relaunch").keep(e.detail, &["from", "why"]),
            "moved" => base("move").kv("by", "rule").keep(e.detail, &["from", "why"]),
            "switch" => base("move").kv("by", "exec").keep(e.detail, &["to"]),
            "refused" => base("refused").kv("src", "log").keep(e.detail, &["at", "how"]),
            "switch_cost" => base("switch_cost").keep(e.detail, &["ctx", "rw", "rw1h", "regen"]).kv("hit", ratio(get(e.detail, "hit").unwrap_or(""))),
            "compacted" => base("compacted").keep(e.detail, &["before", "after", "trigger"]),
            // the shell's count of lines a day's budget kept out of the log
            "dropped" => base("dropped").keep(e.detail, &["kind", "lines", "bytes"]),
            // the leave plan's hours and speeds per account, as the shell decided by them
            "leave_plan" => Line::new(e.at, "leave").kv("agent", e.agent).kv("acct", acct(e.profile)).keep(e.detail, &["hours", "fable_h", "w", "h5", "f", "panes"]),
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

    /// The renewals a reading names, `[week, Fable]`.  `acct` once both of
    /// an account's are known; `renew` when one moves on by more than an
    /// hour: the old time was a renewal.
    fn renewals(&mut self, e: &Event<'_>, trace: &mut Trace) -> [Option<i64>; 2] {
        let a = acct(e.profile);
        let last = self.renews.entry(a.clone()).or_default();
        let was = *last;
        let new = [("week_renews", was[0]), ("fable_renews", was[1])].map(|(k, was)| {
            let t = get(e.detail, k)?.parse::<i64>().ok()?;
            if e.agent == "claude" { named(e.at, t, was) } else { Some(t) }
        });
        *last = [new[0].or(was[0]), new[1].or(was[1])];
        if let [Some(w), Some(f)] = *last
            && was.contains(&None)
        {
            trace.add(Line::new(e.at, "acct").kv("agent", e.agent).kv("acct", &a).kv("week_renews", w.to_string()).kv("fable_renews", f.to_string()));
        }
        for (kind, was, now) in [("week", was[0], new[0]), ("fable", was[1], new[1])] {
            if let (Some(was), Some(now)) = (was, now)
                && now > was + 3600
            {
                trace.add(Line::new(was.min(e.at), "renew").kv("agent", e.agent).kv("acct", &a).kv("kind", kind).kv("seen_at", e.at.to_string()));
            }
        }
        new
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_a_renewal_a_week_from_its_row_is_unknown_unless_the_window_renewed_then() {
        let t = 1_795_000_000;
        let (mut f, mut trace, mut projects) = (Fold::default(), Trace::default(), Projects::load(Path::new("")));
        // omitted twice, named, omitted, then read after the named one passed
        let rows = [(t, t + WEEK), (t + 2, t + 2 + WEEK), (t + 10, t + 500), (t + 20, t + 20 + WEEK), (t + 900, t + 500 + WEEK)];
        for (at, renews) in rows {
            let detail = format!("week=0.2 fable=0.1 week_renews={renews} fable_renews={renews} open=1 measured_at={t}");
            f.event(&Event { at, agent: "claude", sid: "0", kind: "reading", profile: "3", class: "plain", detail: &detail }, &mut projects, &mut trace);
        }
        let text: String = trace.sorted().into_values().flatten().map(|l| l.1).collect();
        let of = |k: &str| text.lines().filter(|l| l.contains(k)).count();
        assert_eq!((of("\tacct\t"), of("\trenew\t"), of("\tread\t")), (1, 2, 5), "{text}");
        assert_eq!(of(" fable=0.1 week_renews=- fable_renews=- open=1 "), 3, "{text}");
        assert!(text.contains(&format!("{}\trenew\tagent=claude acct=P3 kind=week seen_at={}\n", t + 500, t + 900)), "{text}");
        // the scan that meets a renewal reads the next one a week from itself
        assert_eq!(named(t, t + WEEK, Some(t + 1)), Some(t + WEEK));
        assert_eq!(named(t, t + WEEK, Some(t - 60)), None);
    }

    #[test]
    fn events_a_failed_switch_put_back_is_no_move_by_rule() {
        let (mut f, mut trace, mut projects) = (Fold::default(), Trace::default(), Projects::load(Path::new("")));
        for (at, why) in [(100, "plan"), (200, "relaunch")] {
            let detail = format!("from=P{} why={why}", if why == "plan" { 2 } else { 3 });
            f.event(&Event { at, agent: "claude", sid: "7", kind: "moved", profile: "3", class: "plain", detail: &detail }, &mut projects, &mut trace);
        }
        let text: String = trace.sorted().into_values().flatten().map(|l| l.1).collect();
        assert_eq!(text.lines().filter(|l| l.contains("by=rule")).count(), 1, "{text}");
        assert!(text.lines().any(|l| l.contains("by=relaunch") && l.contains("why=relaunch")), "{text}");
    }

    #[test]
    fn events_a_reading_keeps_its_five_hour_window() {
        let t = 1_795_000_000;
        let (mut f, mut trace, mut projects) = (Fold::default(), Trace::default(), Projects::load(Path::new("")));
        let detail = format!("week=0.9 fable=0.6 week_renews={0} fable_renews={0} open=1 five=0.94 five_renews={1} measured_at={t}", t + WEEK, t + 9000);
        f.event(&Event { at: t, agent: "claude", sid: "0", kind: "reading", profile: "10", class: "plain", detail: &detail }, &mut projects, &mut trace);
        let text: String = trace.sorted().into_values().flatten().map(|l| l.1).collect();
        assert!(text.contains(&format!(" open=1 five=0.94 five_renews={} measured_at={t}\n", t + 9000)), "{text}");
    }
}
