//! `sched-sim collect`: copy the new day files, rebuild the trace of
//! every kept day, run the self-checks, and keep the whole under its
//! cap.  Everything it writes is under `out`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use marspot_agent::types::Tokens;

use crate::codex::{self, Used};
use crate::events::{Fold, claude_points, parse};
use crate::panes::PaneHours;
use crate::projects::Projects;
use crate::reconcile::{self, Compared, Hours};
use crate::words::{Line, Trace, day_start, get, ymd};
use crate::{raw, records, side};

pub struct Config {
    pub state: PathBuf,
    pub claude: Vec<PathBuf>,
    pub codex: PathBuf,
    pub out: PathBuf,
    pub cap: u64,
    pub now: i64,
    pub limit: Duration,
    pub threads: usize,
}

#[derive(Debug, Default)]
pub struct Report {
    pub copied: raw::Copied,
    pub days: Vec<String>,
    pub trace_lines: usize,
    pub trace_bytes: u64,
    pub records: (usize, u64, bool),
    pub vs_records: Compared,
    pub vs_hours: Compared,
    pub gate: crate::gate::Gate,
    pub pane_lines: crate::panes::Lines,
    pub codex: CodexCheck,
    pub helpers: crate::helper_use::Found,
    pub deleted: Vec<String>,
}

#[derive(Debug, Default)]
pub struct CodexCheck {
    pub sessions: usize,
    pub matched: usize,
    /// Readings whose account both ways was found, and how many agree.
    pub both: usize,
    pub agree: usize,
    pub by_bound: usize,
}

/// What the Claude event log says beside the trace: points per pane and
/// hour, and each pane's session.
#[derive(Default)]
struct LogSide {
    /// Points per pane and hour of the replies' own times where a line
    /// says them (`cell=`), else of the line's write.
    pane_hours: PaneHours,
    /// Pane-hours holding a line without `cell=`.
    older: BTreeSet<(String, i64)>,
    /// When the first line with `cell=` was written.
    first_cell: Option<i64>,
    /// Points per hour of the replies' own times (as `pane_hours`).
    hours: Hours,
    /// Points per hour of the lines' writes, the hours `alloc_hours` keeps.
    written: Hours,
    sessions: BTreeMap<String, String>,
    /// Every (pane, session) a Claude pane line named.
    bound: BTreeSet<(String, String)>,
    codex_used: Vec<Used>,
    claude_used: crate::panes::PaneUsed,
    codex_sessions: Vec<(i64, String, String)>,
}

impl LogSide {
    fn claude_used(&mut self, e: &crate::events::Event<'_>) {
        let n = |k: &str| get(e.detail, k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let t = Tokens { input: n("in"), cache_5m: n("cc5m"), cache_1h: n("cc1h"), cache_read: n("cr"), output: n("out") };
        let model = get(e.detail, "model").unwrap_or("").to_string();
        let rows = self.claude_used.entry(e.sid.to_string()).or_default();
        // one write's cells of one model are one span of replies
        match rows.last_mut() {
            Some((at, m, sum)) if *at == e.at && *m == model => add(sum, &t),
            _ => rows.push((e.at, model, t)),
        }
        let cell = get(e.detail, "cell").and_then(|v| v.parse::<i64>().ok());
        let hour = reconcile::hour_of(cell.unwrap_or(e.at));
        match cell {
            None => _ = self.older.insert((e.sid.to_string(), hour)),
            Some(_) => _ = self.first_cell.get_or_insert(e.at),
        }
        if let Some((pts, _)) = claude_points(e.detail) {
            *self.pane_hours.entry((e.sid.to_string(), hour)).or_default() += pts;
            *self.hours.entry(hour).or_default() += pts;
            *self.written.entry(reconcile::hour_of(e.at)).or_default() += pts;
        }
    }
}

fn add(a: &mut Tokens, b: &Tokens) {
    a.input += b.input;
    a.cache_5m += b.cache_5m;
    a.cache_1h += b.cache_1h;
    a.cache_read += b.cache_read;
    a.output += b.output;
}

fn log_side(out: &Path) -> LogSide {
    let mut s = LogSide::default();
    for (dir, agent) in [(raw::DAY_DIRS[0], "claude"), (raw::DAY_DIRS[1], "codex")] {
        for p in raw::day_files(out, dir) {
            let text = fs::read_to_string(&p).unwrap_or_default();
            for e in text.lines().filter_map(parse).filter(|e| e.agent == agent) {
                let session = get(e.detail, "session").map(str::to_string);
                match (agent, e.kind) {
                    ("claude", "used") => s.claude_used(&e),
                    ("claude", "bound" | "session") => {
                        if let Some(session) = session {
                            s.bound.insert((e.sid.to_string(), session.clone()));
                            s.sessions.insert(e.sid.to_string(), session);
                        }
                    }
                    ("codex", "used") => {
                        let n = |k: &str| get(e.detail, k).and_then(|v| v.parse().ok()).unwrap_or(0);
                        s.codex_used.push(Used { at: e.at, sid: e.sid.to_string(), acct: format!("P{}", e.profile), input: n("in"), output: n("out") });
                    }
                    ("codex", "bound" | "session") => {
                        if let Some(session) = session {
                            s.codex_sessions.push((e.at, session, format!("P{}", e.profile)));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    s
}

fn side_facts(cfg: &Config, from: i64, trace: &mut Trace) {
    for p in raw::day_files(&cfg.out, raw::DAY_DIRS[2]) {
        side::samples(&p, trace);
    }
    for p in raw::day_files(&cfg.out, raw::DAY_DIRS[3]) {
        side::resets(&p, trace);
    }
    for p in raw::day_files(&cfg.out, raw::DAY_DIRS[4]) {
        side::claims(&p, trace);
    }
    if let Some(p) = raw::copies(&cfg.out, raw::WHOLE_FILES[0]).last() {
        side::lots(p, trace);
    }
    let log = cfg.state.join("helpers/events.log");
    side::helpers(&log, from, trace);
    for n in 1..=7 {
        side::helpers(&log.with_extension(format!("log.{n}")), from, trace);
    }
}

/// The usage feed's Codex wallet samples: when, account, balance.
fn wallets(out: &Path) -> Vec<(i64, String, f64)> {
    let mut w = Vec::new();
    for p in raw::day_files(out, raw::DAY_DIRS[2]) {
        for f in fs::read_to_string(&p).unwrap_or_default().lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
            if f.len() >= 5 && f[1] == "codex" && f[3] == "wallet"
                && let (Ok(at), Ok(b)) = (f[0].parse::<i64>(), f[4].parse::<f64>())
            {
                w.push((at, format!("P{}", f[2]), b));
            }
        }
    }
    w
}

/// The fleet hours of the newest copy of the month files.
fn fleet_hours(out: &Path) -> Hours {
    let mut hours = Hours::new();
    let newest = raw::days(out).into_iter().rev().map(|d| out.join("raw").join(d).join(raw::MONTH_DIR)).find(|p| p.is_dir());
    for p in newest.map(|d| fs::read_dir(d).into_iter().flatten().filter_map(|e| e.ok()).map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default() {
        reconcile::alloc_hours(&fs::read_to_string(&p).unwrap_or_default(), &mut hours);
    }
    hours
}

fn codex_facts(cfg: &Config, side: &LogSide, from: i64, trace: &mut Trace) -> CodexCheck {
    let r = codex::read(&codex::files(&cfg.codex, from), from);
    let matched = codex::match_tokens(&side.codex_used, &r);
    let wallets = wallets(&cfg.out);
    let mut c = CodexCheck { sessions: r.tokens.len(), matched: matched.len(), ..CodexCheck::default() };
    let mut said = BTreeMap::new();
    for x in &r.readings {
        let by_tokens = codex::acct_at(&matched, &x.session, x.at);
        let by_balance = x.balance.and_then(|b| codex::acct_by_balance(&wallets, x.at, b));
        let by_bound = side.codex_sessions.iter().rfind(|(t, s, _)| *s == x.session && *t <= x.at).map(|(_, _, a)| a.clone());
        if let (Some(a), Some(b)) = (&by_tokens, &by_balance) {
            c.both += 1;
            c.agree += usize::from(a == b);
        }
        c.by_bound += usize::from(by_bound.is_some());
        let acct = by_bound.or(by_tokens).or(by_balance).unwrap_or_default();
        // every reply repeats the reading: a session's line only when it changes
        let key = (acct.clone(), x.week.map(f64::to_bits), x.renews, x.balance.map(f64::to_bits), x.reached);
        if said.get(&x.session) == Some(&key) {
            continue;
        }
        said.insert(x.session.clone(), key);
        let l = Line::new(x.at, "read").kv("src", "codex_records").kv("agent", "codex").kv("session", &x.session).kv("acct", acct);
        let l = l.kv("week", x.week.map(|w| w.to_string()).unwrap_or_default()).kv("week_renews", x.renews.map(|t| t.to_string()).unwrap_or_default());
        trace.add(l.kv("balance", x.balance.map(|b| format!("{b:.2}")).unwrap_or_default()).kv("reached", if x.reached { "1" } else { "0" }));
    }
    c
}

fn write_days(out: &Path, trace: Trace, keep: &[String]) -> io::Result<(usize, u64)> {
    let dir = out.join("trace");
    fs::create_dir_all(&dir)?;
    let (mut lines, mut bytes) = (0, 0);
    for (day, rows) in trace.sorted() {
        if !keep.contains(&day) {
            continue;
        }
        let text: String = rows.iter().map(|(_, l)| l.as_str()).collect();
        let tmp = dir.join(format!("{day}.tsv.part"));
        fs::write(&tmp, &text)?;
        fs::rename(&tmp, dir.join(format!("{day}.tsv")))?;
        lines += rows.len();
        bytes += text.len() as u64;
    }
    Ok((lines, bytes))
}

pub fn run(cfg: &Config) -> io::Result<Report> {
    let started = Instant::now();
    let mut rep = Report { copied: raw::copy(&cfg.state, &cfg.out, cfg.now)?, days: raw::days(&cfg.out), ..Report::default() };
    let Some(from) = rep.days.first().and_then(|d| day_start(d)) else { return Ok(rep) };
    let mut projects = Projects::load(&cfg.out.join("projects.tsv"));
    let mut trace = Trace::default();
    let mut fold = Fold::default();
    for dir in &raw::DAY_DIRS[..2] {
        for p in raw::day_files(&cfg.out, dir) {
            fold.file(&p, &mut projects, &mut trace);
        }
    }
    side_facts(cfg, from, &mut trace);
    let side = log_side(&cfg.out);
    rep.codex = codex_facts(cfg, &side, from, &mut trace);
    let files = records::files(&cfg.claude, from);
    let recs = records::read(&files, from, cfg.threads, started + cfg.limit);
    rep.records = (recs.files, recs.bytes, recs.cut);
    let (found, lines) = crate::panes::matches(&side.claude_used, &recs.replies);
    // a pane's session is the one its line names or the one its use matched
    let mut bound = side.bound.clone();
    bound.extend(found.iter().flat_map(|(sid, hits)| hits.iter().filter(|h| h.exact).map(|h| (sid.clone(), h.session.clone()))));
    rep.helpers = crate::helper_use::apply(&cfg.state, from, &bound, &recs.replies, &mut fold.cells);
    fold.flush(&mut trace);
    for r in &recs.refusals {
        trace.add(Line::new(r.at, "refused").kv("src", "records").kv("agent", "claude").kv("session", &r.session).kv("limit", &r.limit));
    }
    (rep.trace_lines, rep.trace_bytes) = write_days(&cfg.out, trace, &rep.days)?;
    let last = reconcile::hour_of(cfg.now) - 3600;
    let rec_hours: Hours = recs.points.iter().fold(Hours::new(), |mut h, ((_, hour), v)| {
        *h.entry(*hour).or_default() += v;
        h
    });
    rep.vs_records = reconcile::compare(&side.hours, &rec_hours, (from, last));
    let hours = fleet_hours(&cfg.out);
    rep.vs_hours = reconcile::compare(&side.written, &hours, (from, last));
    rep.pane_lines = lines;
    rep.gate = crate::gate::judge(&found, &side.pane_hours, &recs.points, &side.older, side.first_cell, &recs.replies);
    write_check(&cfg.out, cfg.now, &rep)?;
    projects.save()?;
    rep.deleted = raw::bound(&cfg.out, cfg.cap)?;
    Ok(rep)
}

/// `check/<day>.tsv`: each hour of both comparisons.
fn write_check(out: &Path, now: i64, rep: &Report) -> io::Result<()> {
    let dir = out.join("check");
    fs::create_dir_all(&dir)?;
    let mut text = String::from("hour\tlog_pts\trecords_pts\talloc_hours_pts\n");
    let hours: BTreeMap<i64, f64> = rep.vs_hours.rows.iter().map(|(h, _, b)| (*h, *b)).collect();
    for (h, a, b) in &rep.vs_records.rows {
        text.push_str(&format!("{h}\t{a:.4}\t{b:.4}\t{:.4}\n", hours.get(h).copied().unwrap_or(0.0)));
    }
    fs::write(dir.join(format!("{}.tsv", ymd(now))), text)
}
