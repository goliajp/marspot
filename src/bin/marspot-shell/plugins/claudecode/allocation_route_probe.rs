//! The probes a full plan pass places through the routing table.

use marspot_agent::sched::level2::route::Newcomer;

use super::{Class, NOTED_CAP, ROUTE, RHO0, acct_word, class_word, high_of, placed_words, wrong};

/// Accounts whose cost a probe's line names, cheapest first.
const COSTS_SAID: usize = 8;

/// One probe newcomer of each class placed through the table as a
/// helper would be, at the default rate and the helper life; the table
/// and its kept placements are left as they were.  Run once per full
/// plan pass, so the ladder's count does not wait on the person starting
/// work.  Only a plain probe can go wrong (a Fable newcomer may use any
/// account), and only when the table has an account whose week is all
/// Fable-usable for it to wrongly pick, room left or not: it is noted
/// whenever the table placed it, short or not, and it went wrong when it
/// landed on such an account while another was left.  The same order of
/// accounts is noted once, so a quiet fleet, or rooms that only shrink,
/// do not count one decision twenty times.  The lines for
/// `sched.route.shadow`.
pub(in crate::plugins::claudecode) fn probe() -> Vec<String> {
    ROUTE.update(|r| {
        if !r.built {
            return Vec::new();
        }
        let order = r.table.order_ids();
        let mut lines = Vec::new();
        for class in [Class::Plain, Class::Restricted] {
            let m = Newcomer { class, rate: RHO0, high: RHO0 * high_of(class), life_h: r.helper_life_h, share: None };
            let p = r.table.clone().place(&m, None);
            let priced = acct_word(r.table.priced_pick(&m, None));
            let counts = class == Class::Plain && p.is_some() && r.table.fable_only_room() && r.probed != order && r.noted.len() < NOTED_CAP;
            if let Some(p) = p.filter(|_| counts) {
                r.noted.push(wrong(class, &p));
                r.probed.clone_from(&order);
            }
            let placed = p.as_ref().map_or_else(|| "table=-".into(), placed_words);
            let costs: Vec<String> = r.table.costs(&m).iter().take(COSTS_SAID).map(|(id, c)| format!("P{id}={c:.2}")).collect();
            let costs = if costs.is_empty() { "-".into() } else { costs.join(",") };
            lines.push(format!("kind=probe class={} {placed} fable_only_room={} counted={} priced={priced} cost={costs}", class_word(class), u8::from(r.table.fable_only_room()), u8::from(counts)));
        }
        lines
    })
}
