//! `sched-sim rules <events> [--from <unix>] [--to <unix>]`: today's
//! rule as built now, run again on the inputs the shell wrote with each
//! decision it logged (`would_move`, `moved`), and set against what the
//! shell decided then.  A difference is a change of rule between the
//! build that logged the line and this one, never of inputs.  Leaving
//! early is chosen outside the rule and is not replayed.

use std::fmt::Write;
use std::path::Path;

use marspot_agent::quota::replay;

/// One logged decision: when, pane, kind, the account column (where a
/// `moved` line's pane went), the line after the fixed columns.  A
/// `moved` line correcting one whose switch failed (`why=relaunch`) is
/// no decision.
fn decisions(text: &str, (from, to): (i64, i64)) -> Vec<(i64, &str, &str, &str, &str)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(7, '\t').collect();
            let t: i64 = f.first()?.parse().ok()?;
            if f.len() != 7 || word(f[6], "why") == Some("relaunch") {
                return None;
            }
            (f[1] == "claude" && matches!(f[3], "would_move" | "moved") && (from..=to).contains(&t)).then(|| (t, f[2], f[3], f[4], f[6]))
        })
        .collect()
}

fn word<'a>(line: &'a str, k: &str) -> Option<&'a str> {
    line.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='))
}

/// The report: per reason, how many lines the rule decides the same way.
pub fn report(text: &str, span: (i64, i64)) -> String {
    let mut by: std::collections::BTreeMap<String, [usize; 3]> = Default::default();
    let mut s = String::new();
    for (t, sid, kind, col, line) in decisions(text, span) {
        let why = word(line, "why").unwrap_or("-");
        let e = by.entry(format!("{kind} {why}")).or_default();
        if why == "leave_early" {
            e[2] += 1;
            continue;
        }
        let rec = match kind {
            "moved" => col.parse::<u8>().ok(),
            _ => word(line, "to").and_then(|x| x.strip_prefix('P')?.parse::<u8>().ok()),
        };
        let Some(now) = replay::replay(line) else {
            e[2] += 1;
            continue;
        };
        if now.map(|x| x.0) == rec && now.is_some_and(|x| x.1.agrees(why)) {
            e[0] += 1;
        } else {
            e[1] += 1;
            let got = now.map_or("stay".to_string(), |(to, w)| format!("P{to}({})", w.word()));
            let _ = writeln!(s, "  differs at={t} sid={sid} {kind} logged=P{}({why}) now={got} day={}", rec.unwrap_or(0), word(line, "day").unwrap_or("-"));
        }
    }
    let mut head = String::new();
    for (k, [same, differ, skipped]) in &by {
        let _ = writeln!(head, "{k}: same={same} differs={differ} not_replayed={skipped}");
    }
    head + &s
}

pub fn cmd(args: &[String]) -> Result<String, String> {
    let path = args.first().ok_or("usage: sched-sim rules <events> [--from <unix>] [--to <unix>]")?;
    let at = |k: &str| -> Result<Option<i64>, String> {
        match args.iter().position(|a| a == k) {
            Some(i) => args.get(i + 1).and_then(|v| v.parse().ok()).map(Some).ok_or(format!("{k} needs a unix second")),
            None => Ok(None),
        }
    };
    let span = (at("--from")?.unwrap_or(i64::MIN), at("--to")?.unwrap_or(i64::MAX));
    let text = crate::genload::read_trace(Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
    let days = crate::days::line(&[Path::new(path)], &text, crate::days::Form::Events, Some("claude"), span);
    Ok(format!("{days}\n{}", report(&text, span)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUTS: &str = "here=2 class=plain rate=0.01 kappa=0.5 bf=0.01 bn=0.03 acc=1:0.6:0.3:50:50:1:0;2:0:0:20:20:0:0;3:0.4:0.2:100:100:1:0 loads=0:0.01;0:0;0:0.01 kind=out horizon=6 rule=waste day=1 lambda=1 margin=0.01 per_day=8 stay=12";

    #[test]
    fn sched_sim_rules_sets_the_rule_as_built_against_each_logged_decision() {
        let (to, why) = replay::replay(INPUTS).expect("inputs read back").expect("a refused pane goes somewhere");
        let (other, w) = (if to == 1 { 3 } else { 1 }, why.word());
        let events = format!(
            "100\tclaude\t7\twould_move\t2\tplain\tto=P{to} why={w} {INPUTS}\n\
             200\tclaude\t7\tmoved\t{other}\tplain\tfrom=P2 why={w} {INPUTS}\n\
             300\tclaude\t7\tmoved\t3\tplain\tfrom=P2 why=leave_early {INPUTS}\n\
             400\tcodex\t9\twould_move\t2\tplain\tto=P{to} why={w} {INPUTS}\n\
             500\tclaude\t7\tmoved\t2\tplain\tfrom=P3 why=relaunch\n"
        );
        let r = report(&events, (i64::MIN, i64::MAX));
        assert!(!r.contains("relaunch"), "a failed switch put back is no decision: {r}");
        assert!(r.contains(&format!("would_move {w}: same=1 differs=0 not_replayed=0")), "{r}");
        assert!(r.contains(&format!("moved {w}: same=0 differs=1 not_replayed=0")), "{r}");
        assert!(r.contains("moved leave_early: same=0 differs=0 not_replayed=1"), "{r}");
        assert!(r.contains(&format!("differs at=200 sid=7 moved logged=P{other}")), "{r}");
        assert_eq!(report(&events, (150, 250)).lines().filter(|l| l.contains("same=")).count(), 1, "only the span");
    }

    /// A resting move onto P7, whose week lapses at its renewal unless the
    /// pane joins it: logged as `waste` before the lapse word existed.
    const LAPSE: &str = "here=4 class=plain rate=0.0165 kappa=0.5 bf=0 bn=0 acc=4:0.2:0.225:40:40:1:0;7:1:0:160:160:1:0 loads=0.006:0.0165;0:0 kind=rest keeper=0 since=5 left= band=0 demand=0 stale_feed=0 known=1 keeps=0 week=0 rule=waste day=0 lambda=1 margin=0.01 per_day=8 stay=12";

    #[test]
    fn sched_sim_rules_a_logged_waste_move_replayed_as_lapse_is_the_same() {
        assert_eq!(replay::replay(LAPSE).expect("inputs read back").map(|x| x.1.word()), Some("lapse-boundary"));
        let events = format!("100\tclaude\t7\twould_move\t4\tplain\tto=P7 why=waste {LAPSE}\n200\tclaude\t8\twould_move\t4\tplain\tto=P7 why=out {LAPSE}\n");
        let r = report(&events, (i64::MIN, i64::MAX));
        assert!(r.contains("would_move waste: same=1 differs=0 not_replayed=0"), "{r}");
        assert!(r.contains("would_move out: same=0 differs=1 not_replayed=0"), "{r}");
    }
}
