//! Whether a decision the run made otherwise than the shell follows
//! from one made otherwise earlier in the same scan.  A resting move
//! decided for a pane is where every pane after it in the scan sees it,
//! so one pane decided otherwise moves the loads of all after it.  Set
//! the earlier panes where the shell's own decisions sent them, the
//! decision is taken again on what the run read otherwise.

use std::collections::BTreeMap;

use super::live;
use crate::quota::choose::loads_split;
use crate::quota::replay::{Inputs, Kind, Rule, Why};
use crate::sched::sim::trace::get;

/// Per pane, the shell's standing target: a logged decision holds until
/// the pane is bound again (`None` from then).
pub struct Standing(BTreeMap<u64, Vec<(i64, Option<u8>)>>);

impl Standing {
    pub fn new(events: &str, agent: &str) -> Standing {
        let mut m: BTreeMap<u64, Vec<(i64, Option<u8>)>> = BTreeMap::new();
        for l in live::lines(events, agent) {
            let entry = match l.kind {
                "bound" => None,
                "would_move" => {
                    let why = get(l.detail, "why").and_then(Why::from_word);
                    let to = get(l.detail, "to").and_then(|x| x.strip_prefix('P')?.parse::<u8>().ok());
                    match (why, to) {
                        (Some(w), Some(to)) if w.resting() && w != Why::LeaveEarly => Some(to),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            m.entry(l.sid).or_default().push((l.at, entry));
        }
        Standing(m)
    }

    /// Where the shell's scan at `t` sends pane `sid`, if anywhere.
    pub fn at(&self, sid: u64, t: i64) -> Option<u8> {
        let v = self.0.get(&sid)?;
        v[..v.partition_point(|x| x.0 <= t)].last()?.1
    }
}

/// One pane of the run's scan: pane, account, speeds, where the run sends it (0: nowhere).
fn rows(table: &str) -> Vec<(u64, u8, f64, f64, u8)> {
    table
        .split(';')
        .filter_map(|r| {
            let f: Vec<&str> = r.split(':').collect();
            Some((f.first()?.parse().ok()?, f.get(1)?.parse().ok()?, f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?, f.get(4)?.parse().ok()?))
        })
        .collect()
}

/// Whether the run's decision for `sid` at `t` (its inputs line `sim`)
/// becomes `want` with the panes before it in `table` sent where the
/// shell's scan sent them.
pub fn follows(sim: &str, table: &str, sid: u64, t: i64, want: (u8, &str), shell: &Standing) -> bool {
    let Some(mut x) = Inputs::decode(sim) else { return false };
    let rows = rows(table);
    let Some(i) = rows.iter().position(|r| r.0 == sid) else { return false };
    let mut differ = false;
    let split: Vec<(Option<u8>, f64, f64)> = rows
        .iter()
        .enumerate()
        .map(|(j, r)| {
            let mut on = r.1;
            if j < i {
                let s = shell.at(r.0, t).unwrap_or(r.1);
                let run = if r.4 == 0 { r.1 } else { r.4 };
                differ |= s != run;
                on = s;
            }
            (Some(on), r.2, r.3)
        })
        .collect();
    if !differ {
        return false;
    }
    let skip = matches!(x.kind, Kind::Out { .. }).then_some(i);
    x.loads = loads_split(&x.accounts, &split, skip);
    let got = x.decide_by(&x.plan(), Rule::of_line(sim));
    decides(got, want)
}

/// The decision rebuilt from the shell's split is the logged move.
pub(super) fn decides(got: Option<(u8, Why)>, want: (u8, &str)) -> bool {
    got.is_some_and(|(to, why)| to == want.0 && why.same_move(want.1))
}
