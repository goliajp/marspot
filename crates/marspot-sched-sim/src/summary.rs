//! What `collect` prints when it is done.

use crate::collect::Report;
use crate::gate;
use crate::reconcile::Compared;

fn compared(name: &str, c: &Compared) -> String {
    let diff = if c.b_total > 0.0 { (c.a_total - c.b_total) / c.b_total * 100.0 } else { 0.0 };
    format!(
        "{name}: {} hours, {} within 2% ({:.1}%); totals {:.2} vs {:.2} points ({diff:+.2}%)\n",
        c.hours,
        c.within,
        c.share_within() * 100.0,
        c.a_total,
        c.b_total
    )
}

pub fn summary(r: &Report) -> String {
    let mut s = String::new();
    s.push_str(&format!("copied: {} files, {} bytes\n", r.copied.files, r.copied.bytes));
    s.push_str(&format!("days kept: {} ({} .. {})\n", r.days.len(), r.days.first().map_or("-", String::as_str), r.days.last().map_or("-", String::as_str)));
    s.push_str(&format!("trace: {} lines, {} bytes\n", r.trace_lines, r.trace_bytes));
    let (files, bytes, cut) = r.records;
    s.push_str(&format!("claude records: {files} files, {bytes} bytes read{}\n", if cut { ", CUT SHORT by the time limit" } else { "" }));
    s.push_str(&compared("report only: event log vs claude records, fleet per hour", &r.vs_records));
    let l = &r.pane_lines;
    s.push_str(&format!(
        "claude used lines matched exactly to a session's replies: {} of {}; of the rest, against the pane's session: {} fewer tokens ({} made up by the next line), {} more\n",
        l.matched, l.lines, l.fewer, l.fewer_made_up, l.more
    ));
    let g = &r.gate;
    let verdict = if gate::passes(&g.judged) {
        "PASS"
    } else if g.judged.hours == 0 {
        "NOT JUDGED (no pane-hour of lines dated by reply time yet)"
    } else {
        "FAIL"
    };
    s.push_str(&format!(
        "gate (per pane and hour inside matched runs, lines dated by reply time; >= {:.0}% of pane-hours within 2% and totals within {:.0}%): {verdict}\n",
        gate::WITHIN_MIN * 100.0,
        gate::TOTAL_MAX * 100.0
    ));
    s.push_str(&compared("  judged pane-hours", &g.judged));
    s.push_str(&compared("  pane-hours before reply-time lines (dated by write), as written, not judged", &g.older));
    s.push_str(&compared("  the same, simulated as dated by the replies' own times, not judged", &g.older_simulated));
    s.push_str(&compared("report only: event log vs alloc_hours, fleet per hour", &r.vs_hours));
    let c = &r.codex;
    s.push_str(&format!(
        "codex: {} sessions with replies, {} matched to a pane by tokens; {} readings placed both by tokens and by balance, {} agree; {} placed by a bound session\n",
        c.sessions, c.matched, c.both, c.agree, c.by_bound
    ));
    if !r.deleted.is_empty() {
        s.push_str(&format!("deleted for the cap: {}\n", r.deleted.join(" ")));
    }
    s
}
