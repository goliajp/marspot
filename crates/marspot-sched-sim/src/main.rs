//! `sched-sim`: the scheduler simulation's tools.
//!
//! `sched-sim run …` runs one policy against one world or trace (`run`).
//!
//! `sched-sim collect --out <dir> [--state <dir>] [--claude <dir>]…
//! [--codex <dir>] [--cap-mb <n>] [--minutes <n>] [--threads <n>]`
//!
//! Copies the day files the app keeps for fifteen days, writes one
//! trace file a day of times and counts (no prompt, answer or task
//! text, and project numbers instead of paths), and checks the event
//! log against the agents' own records.  Reads only local files; writes
//! only under `--out`.

mod codex;
mod collect;
mod events;
mod gate;
mod panes;
mod projects;
mod raw;
mod reconcile;
mod records;
mod run;
mod side;
mod summary;
mod words;

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Everything kept under `--out`, by default.
const CAP_MB: u64 = 200;

fn usage() -> ! {
    eprintln!("usage: sched-sim run --policy today|planner (--world <name> | --trace <file>...) [--seed <n>] [--weeks <n>] [--warmup <n>] [--profile <p>] [--dense]");
    eprintln!("usage: sched-sim collect --out <dir> [--state <dir>] [--claude <projects dir>]... [--codex <sessions dir>] [--cap-mb <n>] [--minutes <n>] [--threads <n>]");
    std::process::exit(2)
}

fn config(args: &[String]) -> collect::Config {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut cfg = collect::Config {
        state: home.join("Library/Caches/marspot"),
        claude: Vec::new(),
        codex: home.join(".codex/sessions"),
        out: PathBuf::new(),
        cap: CAP_MB << 20,
        now: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
        limit: Duration::from_secs(600),
        threads: 4,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let v = it.next().unwrap_or_else(|| usage());
        let n = || v.parse::<u64>().unwrap_or_else(|_| usage());
        match flag.as_str() {
            "--out" => cfg.out = PathBuf::from(v),
            "--state" => cfg.state = PathBuf::from(v),
            "--claude" => cfg.claude.push(PathBuf::from(v)),
            "--codex" => cfg.codex = PathBuf::from(v),
            "--cap-mb" => cfg.cap = n() << 20,
            "--minutes" => cfg.limit = Duration::from_secs(n() * 60),
            "--threads" => cfg.threads = n() as usize,
            _ => usage(),
        }
    }
    if cfg.out.as_os_str().is_empty() {
        usage();
    }
    if cfg.claude.is_empty() {
        cfg.claude.push(home.join(".claude").join("projects"));
    }
    cfg
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("run") {
        match run::parse(&args[1..]).and_then(|a| run::run(&a)) {
            Ok(s) => print!("{s}"),
            Err(e) => {
                eprintln!("sched-sim run: {e}");
                std::process::exit(2);
            }
        }
        return;
    }
    if args.first().map(String::as_str) != Some("collect") {
        usage();
    }
    let cfg = config(&args[1..]);
    let rep = match collect::run(&cfg) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("sched-sim collect: {e}");
            std::process::exit(1);
        }
    };
    print!("{}", summary::summary(&rep));
}


#[cfg(test)]
mod tests;
