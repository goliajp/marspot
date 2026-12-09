//! `fit`, `gen` and `gen-check`: the generated load, from a trace given
//! on the command line (one file, or a directory of day files).

use std::path::Path;

use marspot_agent::sched::sim::r#gen::fit::{Group, Usage};
use marspot_agent::sched::sim::r#gen::{self, Fit};
use marspot_agent::sched::sim::world::{self, World};

/// The trace's text: the file, or every `.tsv` of the directory in name
/// order.
pub fn read_trace(path: &Path) -> std::io::Result<String> {
    if !path.is_dir() {
        return std::fs::read_to_string(path);
    }
    let mut files: Vec<_> = std::fs::read_dir(path)?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "tsv")).collect();
    marspot_sort::all(&mut files);
    let mut text = String::new();
    for f in files {
        text.push_str(&std::fs::read_to_string(f)?);
    }
    Ok(text)
}

fn group_line(g: &Group) -> String {
    let n = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.0}"));
    let usage = match &g.usage {
        Usage::Points { rate, phi, fable_panes } => format!(
            "pts/busy-h fable-panes n={} p50={:.3} other-panes n={} p50={:.3} fable-pane share={} phi fable-panes n={} p50={:.2} other-panes n={} p50={:.2}",
            rate[0].len(),
            rate[0].quantile(0.5).unwrap_or(0.0),
            rate[1].len(),
            rate[1].quantile(0.5).unwrap_or(0.0),
            fable_panes.map_or("-".to_string(), |x| format!("{x:.2}")),
            phi[0].len(),
            phi[0].quantile(0.5).unwrap_or(0.0),
            phi[1].len(),
            phi[1].quantile(0.5).unwrap_or(0.0)
        ),
        Usage::Tokens { hours } => format!("token busy-hours n={}", hours.len()),
    };
    let births: f64 = g.births.0.iter().sum::<f64>() / 7.0;
    let attend = g.attend.iter().sum::<f64>() / 24.0;
    format!(
        "{}\t{}\tinitial={} births/day={births:.2} lives n={} ended={} p50={}s turns n={} p50={}s rests n={} p50={}s busy_h={:.0} {usage} ctx_growth n={} compactions n={} attend_mean={attend:.3} helpers/busy-h={:.3} helper_lives n={}\n",
        g.agent,
        g.proj,
        g.initial_left.len(),
        g.lives.seen(),
        g.lives.ended(),
        n(g.lives.median()),
        g.turns.len(),
        n(g.turns.quantile(0.5)),
        g.rests.len(),
        n(g.rests.quantile(0.5)),
        g.busy_hours,
        g.ctx_growth.len(),
        g.compact_before.len(),
        g.helper_rate,
        g.helper_lives.len(),
    )
}

pub fn describe(fit: &Fit) -> String {
    let mut s = format!("span {}..{} ({:.1} days), {} groups, {} accounts, attendance from {}, g={}\n", fit.start, fit.end, (fit.end - fit.start) as f64 / 86_400.0, fit.groups.len(), fit.accounts.len(), if fit.attend_lines { "attend lines" } else { "boundary user flag" }, fit.growth);
    for g in &fit.groups {
        s.push_str(&group_line(g));
    }
    s
}

fn fail(msg: &str) -> ! {
    eprintln!("sched-sim: {msg}");
    std::process::exit(1)
}

fn load(path: &str) -> (String, Fit) {
    let text = read_trace(Path::new(path)).unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    let fit = r#gen::fit(&text).unwrap_or_else(|| fail(&format!("{path}: no pane lines")));
    (text, fit)
}

fn pick(name: &str) -> &'static World {
    world::world(name).unwrap_or_else(|| fail(&format!("no world {name}")))
}

/// `fit <trace>`.
pub fn fit_cmd(args: &[String]) {
    let Some(path) = args.first() else { fail("usage: sched-sim fit <trace>") };
    print!("{}", describe(&load(path).1));
}

/// `gen <trace> [--world W] [--seed N] [--weeks N]`: the lines on stdout.
pub fn gen_cmd(args: &[String]) {
    let Some(path) = args.first() else { fail("usage: sched-sim gen <trace> [--world W] [--seed N] [--weeks N]") };
    let (world, seed, weeks) = (flag(args, "--world").unwrap_or("base"), flag(args, "--seed").map_or(0, num), flag(args, "--weeks").map_or(1, num));
    let fit = load(path).1;
    for (_, l) in r#gen::generate(&fit, pick(world), seed, weeks as u32) {
        print!("{l}");
    }
}

/// `gen-check <trace> [--seeds N] [--world W]`: the quantile table and
/// PASS or FAIL, true on PASS.
pub fn check_cmd(args: &[String]) -> (bool, String) {
    let Some(path) = args.first() else { fail("usage: sched-sim gen-check <trace> [--seeds N] [--world W]") };
    let (text, fit) = load(path);
    let seeds = flag(args, "--seeds").map_or(20, num);
    let rows = r#gen::check(&text, &fit, pick(flag(args, "--world").unwrap_or("base")), seeds);
    let days = crate::days::line(&[Path::new(path)], &text, crate::days::Form::Trace, None, (fit.start, fit.end));
    (rows.iter().all(|r| r.pass), format!("{}{days}\n{}", describe(&fit), r#gen::table(&rows)))
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn num(v: &str) -> u64 {
    v.parse().unwrap_or_else(|_| fail(&format!("not a number: {v}")))
}
