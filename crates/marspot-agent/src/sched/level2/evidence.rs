//! The routing evidence step `A` counts (`ladder`), from three sources:
//!
//! - Every real routing decision the table makes for a new pane, a
//!   helper, a badge click or a refused pane, short fleet or not, as long
//!   as the table picked an account.  Each is held until its outcome
//!   window (`PLACED_WINDOW_S`) has passed and then judged against what
//!   today's rule picked (`judge`).
//! - Every switch the executor rehearses (at shadow, `A` or `B`): one
//!   whose record replays to its decision at a clean boundary is good,
//!   any record that replays to another decision is bad (`rehearsal`).
//! - The plan's probe newcomers, judged at once by whether they went to
//!   an account with nothing but Fable-usable quota while another was
//!   left (`probe`).
//!
//! The replay test of a held decision reads only what the scans after it
//! saw, inside its window: an account ran out of the newcomer's class
//! when a reading measured after the decision found it closed, its week
//! spent, or (for the restricted class) its Fable window spent; and an
//! account refused when any pane on it was refused after the decision.
//! Either makes that account one that did not hold.  The verdict:
//!
//! 1. bad (`fable_only`) when the placement put an other-model newcomer
//!    on an account with nothing but Fable-usable quota while another
//!    was left (today's `wrong`);
//! 2. bad (`refused_there`) when the table's pick is today's and the
//!    placed pane itself was refused on that account;
//! 3. not counted (`unread`) when nothing in the window was seen of the
//!    table's account, or of today's when the picks differ: no reading
//!    measured after the decision and no refusal on it.  An unread
//!    account is no evidence that it held;
//! 4. bad (`held_less`) when the picks differ, the table's account did
//!    not hold and today's did (today's rule having picked none counts
//!    as not holding);
//! 5. good otherwise: `held` when the table's account held, `none_held`
//!    when neither did.
//!
//! One pane counts once per outcome window and kind: a decision for a
//! pane that already has one of the same kind held is dropped.  A refused
//! pane that cannot leave is routed again on every scan, so its decisions
//! are also keyed on the refusal they answer: each refusal counts once,
//! however long the pane stays refused.
//!
//! Held decisions are capped (`PENDING_CAP`, the newest dropped).  The
//! gate file keeps them with what the scans saw for each (`held_line`),
//! and the refusals counted (`counted_line`): once a scan has taken a
//! decision in, a restart neither loses it nor counts a refusal again.
//! A decision is judged once, when it leaves `held`; the file written
//! after that scan no longer has it.  Of the time the shell was down,
//! the first scan after the restart sees only each account's last
//! reading and each pane's last refusal, each in the window its own time
//! falls in; a decision whose window passed meanwhile is judged on that
//! scan.

use super::ladder::{Change, Ladder, PLACED_WINDOW_S, Step};
use crate::quota::Class;

/// Decisions held for judging at most.
pub const PENDING_CAP: usize = 64;

/// Where a piece of evidence came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Pane,
    Helper,
    Badge,
    Refused,
    Dry,
    Probe,
}

const SOURCES: [Source; 6] = [Source::Pane, Source::Helper, Source::Badge, Source::Refused, Source::Dry, Source::Probe];

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Source::Pane => "pane",
            Source::Helper => "helper",
            Source::Badge => "badge",
            Source::Refused => "refused",
            Source::Dry => "dry",
            Source::Probe => "probe",
        }
    }

    pub fn of(word: &str) -> Option<Source> {
        SOURCES.into_iter().find(|s| s.word() == word)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub bad: bool,
    pub why: &'static str,
}

impl Verdict {
    const fn good(why: &'static str) -> Verdict {
        Verdict { bad: false, why }
    }

    const fn bad(why: &'static str) -> Verdict {
        Verdict { bad: true, why }
    }
}

/// One routing decision the table made, with today's rule's pick beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decision {
    pub kind: Source,
    pub at: i64,
    /// The pane placed; none for a helper.
    pub sid: Option<u64>,
    pub class: Class,
    pub table: u8,
    pub today: Option<u8>,
    /// An other-model newcomer on an account with nothing but
    /// Fable-usable quota while another was left.
    pub wrong: bool,
}

/// What one scan read of an account: when, and whether each class
/// (restricted, plain) had run out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub id: u8,
    pub measured_at: i64,
    pub out: [bool; 2],
}

/// A pane's last refusal, on the account it was on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub sid: u64,
    pub on: u8,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    d: Decision,
    table_out: bool,
    today_out: bool,
    refused_there: bool,
    /// Something in the window was seen of the table's account, and of
    /// today's.
    table_seen: bool,
    today_seen: bool,
}

/// What became of a decision handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    Held,
    /// The same pane has a decision of this kind held, or this refusal
    /// was counted already.
    Again,
    /// The cap left no room for it.
    Full,
}

/// The decisions waiting for their outcome window to pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    held: Vec<Held>,
    /// The refusals counted, newest last: the pane and its refusal time.
    counted: Vec<(u64, Option<i64>)>,
}

impl Pending {
    /// Holds `d`.  `refusal` is, for a refused pane, the time of the
    /// refusal the decision answers.
    pub fn add(&mut self, d: Decision, refusal: Option<i64>) -> Added {
        if let Some(sid) = d.sid {
            let held = self.held.iter().any(|h| h.d.kind == d.kind && h.d.sid == Some(sid) && d.at - h.d.at < PLACED_WINDOW_S);
            let counted = d.kind == Source::Refused && self.counted.contains(&(sid, refusal));
            if held || counted {
                return Added::Again;
            }
        }
        if self.held.len() >= PENDING_CAP {
            return Added::Full;
        }
        if let (Source::Refused, Some(sid)) = (d.kind, d.sid) {
            // full, the oldest is forgotten: a pane still refused by it
            // after sixty-four newer refusals counts it once more
            if self.counted.len() >= PENDING_CAP {
                self.counted.remove(0);
            }
            self.counted.push((sid, refusal));
        }
        let today_alone = d.today.is_none_or(|t| t == d.table);
        self.held.push(Held { d, table_out: false, today_out: d.today.is_none(), refused_there: false, table_seen: false, today_seen: today_alone });
        Added::Held
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// The refusals counted, as the gate file's `refused_counted=` line:
    /// `<sid>@<refused at>` (`-` for no time), comma separated, or `-`.
    pub fn counted_line(&self) -> String {
        let words: Vec<String> = self.counted.iter().map(|(sid, at)| format!("{sid}@{}", at.map_or("-".into(), |a| a.to_string()))).collect();
        format!("{COUNTED}={}\n", if words.is_empty() { "-".into() } else { words.join(",") })
    }

    /// The decisions held, as the gate file's `held=` line, oldest first:
    /// `<kind>:<at>:<sid>:<class>:<table>:<today>:<flags>` (`-` for no
    /// sid or no pick of today's; class `plain` or `restricted`; flags
    /// six `0`/`1`: wrong, table out, today out, refused there, table
    /// seen, today seen), comma separated, or `-`.
    pub fn held_line(&self) -> String {
        let words: Vec<String> = self.held.iter().map(held_word).collect();
        format!("{HELD}={}\n", if words.is_empty() { "-".into() } else { words.join(",") })
    }

    /// The decisions held and the refusals counted as the gate file
    /// `text` keeps them.  A file without a line, or with one that cannot
    /// be read, keeps none of that line: at worst a decision held before
    /// the restart is not judged, or a refusal still refused counts once
    /// more.
    pub fn from_gate(text: &str) -> Pending {
        let line = text.lines().find_map(|l| l.strip_prefix(HELD)?.strip_prefix('='));
        let mut held = match line {
            None | Some("-") => Vec::new(),
            Some(v) => v.split(',').map(held_of).collect::<Option<Vec<_>>>().unwrap_or_default(),
        };
        held.truncate(PENDING_CAP);
        Pending { held, ..Pending::with_counted(text) }
    }

    fn with_counted(text: &str) -> Pending {
        let line = text.lines().find_map(|l| l.strip_prefix(COUNTED)?.strip_prefix('='));
        let one = |w: &str| -> Option<(u64, Option<i64>)> {
            let (sid, at) = w.split_once('@')?;
            Some((sid.parse().ok()?, if at == "-" { None } else { Some(at.parse().ok()?) }))
        };
        let counted = match line {
            None | Some("-") => Vec::new(),
            Some(v) => v.split(',').map(one).collect::<Option<Vec<_>>>().unwrap_or_default(),
        };
        let start = counted.len().saturating_sub(PENDING_CAP);
        Pending { held: Vec::new(), counted: counted[start..].to_vec() }
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// What one scan saw, for every decision whose window it falls in.
    pub fn observe(&mut self, readings: &[Reading], refusals: &[Refusal]) {
        for h in &mut self.held {
            let (from, end) = (h.d.at, h.d.at + PLACED_WINDOW_S);
            let c = usize::from(h.d.class == Class::Plain);
            let refused = |f: &Refusal| f.at > from && f.at <= end;
            let fresh = |r: &&Reading| r.measured_at > from && r.measured_at <= end;
            let refused_on = |id: u8| refusals.iter().any(|f| f.on == id && refused(f));
            let out = |id: u8| readings.iter().filter(fresh).any(|r| r.id == id && r.out[c]) || refused_on(id);
            let seen = |id: u8| readings.iter().filter(fresh).any(|r| r.id == id) || refused_on(id);
            h.table_out |= out(h.d.table);
            h.today_out |= h.d.today.is_some_and(out);
            h.table_seen |= seen(h.d.table);
            h.today_seen |= h.d.today.is_some_and(seen);
            h.refused_there |= h.d.sid.is_some_and(|s| refusals.iter().any(|f| f.sid == s && f.on == h.d.table && refused(f)));
        }
    }

    /// The decisions whose window has passed by `now`, judged, oldest
    /// first; `None` for one not counted.
    pub fn due(&mut self, now: i64) -> Vec<(Decision, Option<Verdict>)> {
        let mut out = Vec::new();
        self.held.retain(|h| {
            let over = now - h.d.at >= PLACED_WINDOW_S;
            if over {
                out.push((h.d, judge(h)));
            }
            !over
        });
        out
    }
}

const COUNTED: &str = "refused_counted";
const HELD: &str = "held";

fn class_word(c: Class) -> &'static str {
    match c {
        Class::Plain => "plain",
        Class::Restricted => "restricted",
    }
}

fn held_word(h: &Held) -> String {
    let d = &h.d;
    let opt = |v: Option<String>| v.unwrap_or_else(|| "-".into());
    let flags: String = [d.wrong, h.table_out, h.today_out, h.refused_there, h.table_seen, h.today_seen].iter().map(|f| if *f { '1' } else { '0' }).collect();
    format!("{}:{}:{}:{}:{}:{}:{flags}", d.kind.word(), d.at, opt(d.sid.map(|s| s.to_string())), class_word(d.class), d.table, opt(d.today.map(|t| t.to_string())))
}

/// `-` as none; `None` when the word does not read.
fn opt<T: std::str::FromStr>(v: &str) -> Option<Option<T>> {
    if v == "-" { Some(None) } else { v.parse().ok().map(Some) }
}

fn held_of(w: &str) -> Option<Held> {
    let f: Vec<&str> = w.split(':').collect();
    let [kind, at, sid, class, table, today, flags] = f[..] else { return None };
    let class = [Class::Plain, Class::Restricted].into_iter().find(|c| class_word(*c) == class)?;
    let bits: Vec<bool> = flags
        .chars()
        .map(|c| match c {
            '0' => Some(false),
            '1' => Some(true),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let [wrong, table_out, today_out, refused_there, table_seen, today_seen] = bits[..] else { return None };
    let d = Decision { kind: Source::of(kind)?, at: at.parse().ok()?, sid: opt(sid)?, class, table: table.parse().ok()?, today: opt(today)?, wrong };
    Some(Held { d, table_out, today_out, refused_there, table_seen, today_seen })
}

/// Why a decision was not counted.
pub const UNREAD: &str = "unread";

fn judge(h: &Held) -> Option<Verdict> {
    if h.d.wrong {
        return Some(Verdict::bad("fable_only"));
    }
    let same = Some(h.d.table) == h.d.today;
    if same && h.refused_there {
        return Some(Verdict::bad("refused_there"));
    }
    if !h.table_seen || !h.today_seen {
        return None;
    }
    if !same && h.table_out && !h.today_out {
        return Some(Verdict::bad("held_less"));
    }
    Some(Verdict::good(if h.table_out { "none_held" } else { "held" }))
}

/// A rehearsed record as evidence: `switch` it decided a switch, `same`
/// it replays to its decision, `delivered` a rehearsed notice went out
/// `NOTICE_S` before it (older logs say `clean` / `unclean`).  `None` for
/// a record that replays and is no switch: it says nothing either way.
pub fn rehearsal(switch: bool, same: bool, delivered: bool) -> Option<Verdict> {
    match (same, switch, delivered) {
        (false, _, _) => Some(Verdict::bad("mismatch")),
        (true, false, _) => None,
        (true, true, false) => Some(Verdict::bad("undelivered")),
        (true, true, true) => Some(Verdict::good("delivered")),
    }
}

impl Ladder {
    /// One judged piece of routing evidence from `kind`.  Advances no
    /// higher than `max`.
    pub fn evidence(&mut self, kind: Source, v: Verdict, now: i64, max: Step) -> Option<Change> {
        if !v.bad {
            let n = match kind {
                Source::Dry => &mut self.ev_dry,
                Source::Probe => &mut self.ev_probe,
                _ => &mut self.ev_placed,
            };
            *n = n.saturating_add(1);
        }
        self.routed(v.bad, now, max)
    }
}

/// A probe the table placed: `wrong` as for a decision.
pub fn probe(wrong: bool) -> Verdict {
    if wrong { Verdict::bad("fable_only") } else { Verdict::good("right") }
}

#[cfg(test)]
#[path = "evidence_tests.rs"]
mod tests;
