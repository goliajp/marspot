//! `sched-sim`: the scheduler simulation's tools.
//!
//! `sched-sim run …` runs one policy against one world or trace (`run`).
//!
//! `sched-sim calibrate <trace> [--to <unix>] [--events <dir>] [--log <file>]`:
//! C1 and C2 (`calibrate`).
//!
//! `sched-sim demand <trace> [--world W] [--seeds N]`: the demand a run
//! is handed, the trace's against generated worlds' (`demand`).
//!
//! `sched-sim worlds --fit <trace> …`: the world check, every world on
//! many seeds, each policy against today's rule with an interval (`worlds`).
//!
//! `sched-sim pane <trace> --sid N --from <unix> --to <unix>`: what v5
//! would have done with one recorded pane, and when (`pane`).
//!
//! `sched-sim strand-day`: a made-up trace shaped like a day that
//! stranded Fable room, for `run --trace` (`strand_day`).
//!
//! `sched-sim rules <events> [--from <unix>] [--to <unix>]`: today's rule
//! as built now on the inputs the shell logged with its decisions (`rules`).
//!
//! `sched-sim route <events> --log <shell log>... [--from <unix>] [--to <unix>]`:
//! the routing table's live placements against its shadow lines (`route`).
//!
//! Every replay of a record (`run --trace`, `calibrate`, `demand`,
//! `gen-check`, `pane`, `rules`, `route`) prints a `days` line for the
//! span it replayed: rows dropped, days without a file (`days`).
//!
//! `sched-sim collect --out <dir> [--state <dir>] [--claude <dir>]…
//! [--codex <dir>] [--cap-mb <n>] [--minutes <n>] [--threads <n>]`
//!
//! `sched-sim fit <trace>`, `sched-sim gen <trace> [--world W] [--seed N]
//! [--weeks N]`, `sched-sim gen-check <trace> [--seeds N] [--world W]`:
//! the load model fitted from a trace (a file or a directory of day
//! files), a world drawn from it, and the generated load set against
//! the trace at its quantiles.
//!
//! Copies the day files the app keeps for fifteen days, writes one
//! trace file a day of times and counts (no prompt, answer or task
//! text, and project numbers instead of paths), and checks the event
//! log against the agents' own records.  Reads only local files; writes
//! only under `--out`.

mod calib_v5;
mod calibrate;
mod codex;
mod collect;
mod days;
mod demand;
mod events;
mod gate;
mod genload;
mod helper_use;
mod pane;
mod panes;
mod projects;
mod raw;
mod reconcile;
mod records;
mod route;
mod rules;
mod run;
mod side;
mod strand_accts;
mod strand_day;
mod summary;
mod words;
mod worlds;

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Everything kept under `--out`, by default.
const CAP_MB: u64 = 200;

fn usage() -> ! {
    eprintln!("usage: sched-sim fit|gen|gen-check <trace> ...");
    eprintln!("usage: sched-sim calibrate <trace> [--to <unix>] [--events <alloc_events>] [--log <shell log>] [--beside <alloc_events> [--lines]]");
    eprintln!("usage: sched-sim demand <trace> [--world W] [--seeds N] [--holdout-days D]");
    eprintln!("usage: sched-sim pane <trace> --sid N --from <unix> --to <unix> [--fit <trace>]");
    eprintln!("usage: sched-sim strand-day > <file>");
    eprintln!("usage: sched-sim rules <events> [--from <unix>] [--to <unix>]");
    eprintln!("usage: sched-sim route <alloc_events> --log <shell log>... [--from <unix>] [--to <unix>]");
    eprintln!("usage: sched-sim run --policy today|planner|value|v5 (--world <name> | --trace <file>...) [--seed <n>] [--weeks <n>] [--warmup <n>] [--profile <p>] [--past-day <points>] [--dense] [--moves] [--measured] [--calib] [--accounts] [--fives]");
    eprintln!("usage: sched-sim worlds --fit <trace> [--worlds base,pure,twins,slack] [--seeds N] [--weeks N] [--warmup N] [--policies today,value,v5] [--profile p] [--threads N] [--self-check N]");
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
    match args.first().map(String::as_str) {
        Some("collect") => {}
        Some("fit") => return genload::fit_cmd(&args[1..]),
        Some("gen") => return genload::gen_cmd(&args[1..]),
        Some("calibrate") => match calibrate::cmd(&args[1..]) {
            Ok((pass, s)) => {
                print!("{s}");
                std::process::exit(i32::from(!pass));
            }
            Err(e) => {
                eprintln!("sched-sim calibrate: {e}");
                std::process::exit(2);
            }
        },
        Some("rules") => match rules::cmd(&args[1..]) {
            Ok(s) => return print!("{s}"),
            Err(e) => {
                eprintln!("sched-sim rules: {e}");
                std::process::exit(2);
            }
        },
        Some("route") => match route::cmd(&args[1..]) {
            Ok(s) => return print!("{s}"),
            Err(e) => {
                eprintln!("sched-sim route: {e}");
                std::process::exit(2);
            }
        },
        Some("demand") => match demand::cmd(&args[1..]) {
            Ok((pass, s)) => {
                print!("{s}");
                std::process::exit(i32::from(!pass));
            }
            Err(e) => {
                eprintln!("sched-sim demand: {e}");
                std::process::exit(2);
            }
        },
        Some("worlds") => match worlds::parse(&args[1..]).and_then(|a| worlds::run(&a)) {
            Ok((pass, s)) => {
                print!("{s}");
                std::process::exit(i32::from(!pass));
            }
            Err(e) => {
                eprintln!("sched-sim worlds: {e}");
                std::process::exit(2);
            }
        },
        Some("pane") => match pane::cmd(&args[1..]) {
            Ok(s) => return print!("{s}"),
            Err(e) => {
                eprintln!("sched-sim pane: {e}");
                std::process::exit(2);
            }
        },
        Some("strand-day") => return print!("{}", strand_day::text()),
        Some("gen-check") => {
            let (pass, s) = genload::check_cmd(&args[1..]);
            print!("{s}");
            std::process::exit(i32::from(!pass));
        }
        Some("run") => match run::parse(&args[1..]).and_then(|a| run::run(&a)) {
            Ok(s) => return print!("{s}"),
            Err(e) => {
                eprintln!("sched-sim run: {e}");
                std::process::exit(2);
            }
        },
        _ => usage(),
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
#[cfg(test)]
mod strand_tests;
#[cfg(test)]
mod days_tests;
