//! Gemini's accounts in the account model.  Nothing reads a Gemini
//! account's usage: what is known is the refusals panes have seen,
//! each a daily window over a model, Pro, or the whole account read as
//! used up until gemini said it resets.  Windows never refused, the AI
//! credits balance and stored resets are not read.

use std::collections::HashMap;

use marspot_agent::types::account::{Account, Scope, Span, Window};

use super::alloc::{PaneIn, Refused};
use super::quota::Scope as Refusing;

pub(super) const AGENT: &str = "gemini";

/// Account `ids` with the refusals in `refused` still in force at `now`.
pub(super) fn accounts(ids: &[u8], refused: &HashMap<(u8, Refusing), Refused>, now: i64) -> Vec<Account> {
    ids.iter()
        .map(|&id| {
            let mut live: Vec<(&Refusing, &Refused)> = refused.iter().filter(|((a, _), r)| *a == id && r.resets_at > now).map(|((_, s), r)| (s, r)).collect();
            marspot_sort::by_key(&mut live, |(s, _)| s.word());
            let windows = live
                .iter()
                .map(|(s, r)| Window {
                    span: Span::Day,
                    scope: if **s == Refusing::Any { Scope::All } else { Scope::Model(s.word()) },
                    used: Some(1.0),
                    renews_at: Some(r.resets_at),
                    observed_at: r.at,
                    inside: None,
                })
                .collect();
            let refusing = live.iter().any(|(s, _)| **s == Refusing::Any).then_some(true);
            Account { agent: AGENT, profile: id, billing_group: None, windows, grants: None, wallet: None, refusing }
        })
        .collect()
}

/// The refusals `panes` met since their gemini started, for the usage
/// feed, with the reset only when gemini gave it.
pub(super) fn hear(panes: &[PaneIn]) {
    for p in panes {
        for r in [&p.refused, &p.on_screen].into_iter().flatten().filter(|r| r.at >= p.started_at) {
            crate::plugins::usage::gemini::heard_refusal(p.profile, r.scope.clone(), r.at, r.stated.then_some(r.resets_at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::gemini::quota::from_error;

    const NOW: i64 = 1_795_900_000;

    #[test]
    fn each_account_reads_field_by_field() {
        // gemini's own error record when a model's daily quota ran out
        let text = "[API Error: You have exhausted your daily quota on this model.]";
        let r = from_error(text, NOW - 600, Some("gemini-2.5-pro")).expect("a refusal");
        let mut refused = HashMap::new();
        refused.insert((1, r.scope.clone()), Refused { at: r.at, resets_at: r.resets_at });
        refused.insert((2, Refusing::Any), Refused { at: NOW - 60, resets_at: NOW + 3_600 });
        refused.insert((2, Refusing::Pro), Refused { at: NOW - 7_200, resets_at: NOW - 1 });
        let got = accounts(&[1, 2, 3], &refused, NOW);
        let day = |scope: Scope, at: i64, renews: i64| Window { span: Span::Day, scope, used: Some(1.0), renews_at: Some(renews), observed_at: at, inside: None };
        // (profile, windows, refusing)
        let table: [(u8, Vec<Window>, Option<bool>); 3] = [
            (1, vec![day(Scope::Model("gemini-2.5-pro".into()), NOW - 600, r.resets_at)], None),
            // the Pro refusal has ended
            (2, vec![day(Scope::All, NOW - 60, NOW + 3_600)], Some(true)),
            (3, Vec::new(), None),
        ];
        assert!(r.resets_at > NOW, "the refusal is in force");
        for ((p, windows, refusing), a) in table.into_iter().zip(&got) {
            assert_eq!((a.agent, a.profile, &a.billing_group, &a.grants, &a.wallet), ("gemini", p, &None, &None, &None), "P{p}");
            assert_eq!(a.windows, windows, "P{p}");
            assert_eq!(a.refusing, refusing, "P{p}");
        }
    }
}
