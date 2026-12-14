//! How freely marspot moves panes between accounts: `sched.profile`,
//! and single numbers of it overridden as `sched.<name> = <number>`.
//!
//! `steady` switches only when it must and protects nothing by rule;
//! `balanced`, the default, switches a working pane at a boundary after
//! a notice and keeps other models off what only Fable can use;
//! `full` switches soonest and most often.  A word that names no
//! profile reads as `steady`, the most careful; a missing line is the
//! default.  The overrides are read here as numbers by name and checked
//! by the planner, which knows their ranges; the panel never writes
//! them, so a hand-written line is kept as written.
//!
//! `sched.value_moves` says what happens to the moves the planner
//! values off the wrong kind of room: `dryrun` (the default) logs each
//! one worth making and makes none, `live` makes them, any other word
//! reads as `off`.  The valuation itself runs and is logged either way.
//!
//! `sched.credits` says when a Codex account's paid credits may be
//! spent: `last-chosen` only when no other account has plan allowance
//! left; `hold` never; `free` without limit.  A missing line, a bare
//! `last` or any other word is undecided: helpers spend no credits, and a
//! pane on an account spending them is moved off it as under
//! `last-chosen`.  `last` is no choice because builds up to 0.25.0 wrote
//! it as the default into every file they rewrote; those builds read
//! `last-chosen` as their `last`, and a rewrite by one turns it back into
//! undecided.  Only [`super::write_credits`] writes the line.
//!
//! Two words steer the ladder by which the planner goes live, both
//! written by hand and kept as written:
//!
//! - `sched.ladder_max = shadow|a|b|c|d|e` caps the step it may stand
//!   on; a ladder above the cap is held at it, and below `c` the
//!   executor only rehearses.  A missing line is no cap; a word that
//!   names no step reads as `shadow`, the most careful.
//! - `sched.gate_rollback = <unix seconds> <reason-word>` rolls the
//!   ladder back as its own rollback conditions do, once per stamp newer
//!   than the last one applied; `sched.gate_reset = <unix seconds>`,
//!   stamped after it, lets it climb again.

use super::{AgentAllocation, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SchedProfile {
    Steady,
    #[default]
    Balanced,
    Full,
}

impl SchedProfile {
    pub(super) fn parse(v: &str) -> Self {
        match v.to_ascii_lowercase().as_str() {
            "balanced" => Self::Balanced,
            "full" => Self::Full,
            _ => Self::Steady,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steady => "steady",
            Self::Balanced => "balanced",
            Self::Full => "full",
        }
    }

    /// The next profile, for a control that steps through them.
    pub fn next(self) -> Self {
        match self {
            Self::Steady => Self::Balanced,
            Self::Balanced => Self::Full,
            Self::Full => Self::Steady,
        }
    }
}

/// When paid credits may be spent, see the module note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SchedCredits {
    #[default]
    Undecided,
    Hold,
    Last,
    Free,
}

impl SchedCredits {
    fn parse(v: &str) -> Self {
        match v.to_ascii_lowercase().as_str() {
            "hold" => Self::Hold,
            "last-chosen" => Self::Last,
            "free" => Self::Free,
            _ => Self::Undecided,
        }
    }

    /// New work may be placed on an account because of its credits: only
    /// a person's choice allows it.
    pub fn places_on_credits(self) -> bool {
        matches!(self, Self::Last | Self::Free)
    }

    /// A running pane on a paying account is moved onto plan allowance.
    pub fn moves_off_paying(self) -> bool {
        matches!(self, Self::Undecided | Self::Last)
    }

    /// The word on its line in the file.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Undecided => "undecided",
            Self::Hold => "hold",
            Self::Last => "last-chosen",
            Self::Free => "free",
        }
    }
}

/// Overrides kept at most; a file with more keeps the first ones.
const OVERRIDES_CAP: usize = 32;

/// `sched.profile`, and the numeric `sched.*` overrides in file order.
#[derive(Debug, Clone, PartialEq)]
pub struct SchedSettings {
    pub profile: SchedProfile,
    pub credits: SchedCredits,
    /// `codex.allocation`: whether a codex pane the shared allocation
    /// would move is switched (`live`), only recorded as it would be
    /// (`dryrun`) or neither (`off`). The default simulates forecast
    /// moves and acts on confirmed refusals.
    pub codex: AgentAllocation,
    codex_explicit: bool,
    /// `sched.value_moves`, see the module note.
    pub value_moves: AgentAllocation,
    pub overrides: Vec<(String, f64)>,
    /// `sched.ladder_max`, lowercased, as written.
    pub ladder_max: Option<String>,
    /// `sched.gate_rollback`: the stamp, and the word after it as written.
    pub gate_rollback: Option<(i64, String)>,
}

impl Default for SchedSettings {
    fn default() -> Self {
        Self { profile: SchedProfile::default(), credits: SchedCredits::default(), codex: AgentAllocation::DryRun, codex_explicit: false, value_moves: AgentAllocation::DryRun, overrides: Vec::new(), ladder_max: None, gate_rollback: None }
    }
}

impl SchedSettings {
    pub fn codex_move_mode(&self, refused: bool) -> AgentAllocation {
        if !self.codex_explicit && self.codex == AgentAllocation::DryRun && refused {
            AgentAllocation::Live
        } else {
            self.codex
        }
    }

    /// A refused pane may be moved to an account that would spend paid
    /// credits on it: where credits were chosen, or the person turned
    /// every planned move on.
    pub fn refusal_moves_may_pay(&self) -> bool {
        self.codex_explicit || self.credits.places_on_credits()
    }
}

pub(super) fn value_of(s: &Settings, key: &str) -> Option<String> {
    match key {
        "sched.profile" => Some(s.sched.profile.as_str().to_string()),
        "codex.allocation" => Some(s.sched.codex.as_str().to_string()),
        "sched.value_moves" => Some(s.sched.value_moves.as_str().to_string()),
        _ => None,
    }
}

/// Apply `key = v` when it is `sched.profile` or a numeric `sched.*`
/// override; false otherwise.
pub(super) fn parse_key(s: &mut Settings, key: &str, v: &str) -> bool {
    if key == "sched.profile" {
        s.sched.profile = SchedProfile::parse(v);
        return true;
    }
    if key == "sched.credits" {
        s.sched.credits = SchedCredits::parse(v);
        return true;
    }
    if key == "codex.allocation" {
        s.sched.codex = AgentAllocation::parse(v);
        s.sched.codex_explicit = true;
        return true;
    }
    if key == "sched.value_moves" {
        s.sched.value_moves = AgentAllocation::parse(v);
        return true;
    }
    if key == "sched.ladder_max" {
        s.sched.ladder_max = Some(bounded(v).to_ascii_lowercase());
        return true;
    }
    if key == "sched.gate_rollback" {
        let mut words = v.split_whitespace();
        s.sched.gate_rollback = words.next().and_then(|t| t.parse().ok()).map(|t| (t, bounded(words.next().unwrap_or_default()).to_string()));
        return true;
    }
    let Some(name) = key.strip_prefix("sched.") else { return false };
    let Ok(n) = v.parse::<f64>() else { return false };
    if !n.is_finite() {
        return false;
    }
    let o = &mut s.sched.overrides;
    match o.iter().position(|(k, _)| k == name) {
        Some(i) => o[i].1 = n,
        None if o.len() < OVERRIDES_CAP => o.push((name.to_string(), n)),
        None => {}
    }
    true
}

/// A hand-written word, at most `WORD_MAX` bytes of it.
const WORD_MAX: usize = 32;

fn bounded(v: &str) -> &str {
    let mut end = v.len().min(WORD_MAX);
    while !v.is_char_boundary(end) {
        end -= 1;
    }
    &v[..end]
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{SchedCredits, SchedProfile};

    #[test]
    fn sched_profile_reads_and_writes_back_and_an_unknown_word_is_steady() {
        assert_eq!(Settings::default().sched.profile, SchedProfile::Balanced);
        for (word, want) in [("steady", SchedProfile::Steady), ("Balanced", SchedProfile::Balanced), ("full", SchedProfile::Full), ("fast", SchedProfile::Steady), ("", SchedProfile::Steady)] {
            let body = format!("sched.profile = {word}\n");
            let s = parse(&body);
            assert_eq!(s.sched.profile, want, "{word:?}");
            assert_eq!(parse(&render(&s, &body)).sched.profile, want, "{word:?} after a rewrite");
        }
        assert_eq!(value_of(&parse("sched.profile = full\n"), "sched.profile"), "full");
        assert!(render(&Settings::default(), "").contains("sched.profile = balanced\n"));
    }

    #[test]
    fn sched_overrides_are_read_by_name_and_kept_by_a_rewrite() {
        let body = "sched.profile = full\nsched.min_stay_h = 2\nsched.min_stay_h = 2.5\nsched.per_day = x\nsched.reset = dryrun\n";
        let s = parse(body);
        assert_eq!(s.sched.overrides, vec![("min_stay_h".to_string(), 2.5)]);
        assert_eq!(s.sched_reset, AgentAllocation::DryRun, "the reset switch is not an override");
        let mut changed = s.clone();
        changed.sched.profile = SchedProfile::Steady;
        let out = render(&changed, body);
        assert!(out.contains("sched.profile = steady\nsched.min_stay_h = 2\nsched.min_stay_h = 2.5\n"), "{out}");
        assert_eq!(parse(&out).sched.overrides, s.sched.overrides);
        assert_eq!(SchedProfile::Full.next(), SchedProfile::Steady);
    }

    /// Only a word nothing ever wrote as a default is a choice; every
    /// line is kept as written by a rewrite.
    #[test]
    fn sched_credits_is_undecided_until_a_person_chose() {
        use SchedCredits::{Free, Hold, Last, Undecided};
        assert_eq!(parse("").sched.credits, Undecided, "a missing line");
        for (word, want) in [("hold", Hold), ("Free", Free), ("last-chosen", Last), ("last", Undecided), ("LAST", Undecided), ("never", Undecided), ("undecided", Undecided)] {
            let body = format!("sched.credits = {word}\n");
            let s = parse(&body);
            assert_eq!(s.sched.credits, want, "{word:?}");
            assert!(s.sched.overrides.is_empty(), "not a numeric override");
            let out = render(&s, &body);
            assert!(out.starts_with(&body), "{word:?} is left as written: {out}");
            assert_eq!(out.matches("sched.credits").count(), 1);
        }
        assert!(!render(&Settings::default(), "").contains("sched.credits"), "a write adds no credits line");
        for c in [Hold, Last, Free] {
            assert_eq!(parse(&format!("sched.credits = {}\n", c.as_str())).sched.credits, c);
        }
        assert_eq!([Undecided, Hold, Last, Free].map(SchedCredits::places_on_credits), [false, false, true, true]);
        assert_eq!([Undecided, Hold, Last, Free].map(SchedCredits::moves_off_paying), [true, false, true, false]);
    }

    /// A 0.25.0 build reads `hold` and `free` as they are and anything
    /// else as `last`, and writes what it read: a choice that passed
    /// through one is kept or falls back to undecided, never to another
    /// choice.
    #[test]
    fn a_credits_choice_rewritten_by_0_25_0_never_turns_into_spending() {
        use SchedCredits::{Free, Hold, Last, Undecided};
        let older = |word: &str| match word {
            "hold" => "hold",
            "free" => "free",
            _ => "last",
        };
        for (chosen, want) in [(Undecided, Undecided), (Hold, Hold), (Last, Undecided), (Free, Free)] {
            let back = parse(&format!("sched.credits = {}\n", older(chosen.as_str())));
            assert_eq!(back.sched.credits, want, "{chosen:?}");
        }
    }

    #[test]
    fn a_refusal_move_may_pay_only_where_a_person_chose() {
        for (body, want) in [
            ("", false),
            ("sched.credits = last\n", false),
            ("sched.credits = hold\n", false),
            ("codex.allocation = live\n", true),
            ("sched.credits = last-chosen\n", true),
            ("sched.credits = free\n", true),
        ] {
            assert_eq!(parse(body).sched.refusal_moves_may_pay(), want, "{body:?}");
        }
    }

    /// Defaults act on a confirmed refusal, while an explicit choice
    /// applies to every planned move and survives a settings rewrite.
    #[test]
    fn codex_allocation_is_a_dry_run_unless_written_live_or_off() {
        let body = render(&Settings::default(), "");
        assert!(!body.contains("codex.allocation"));
        let defaults = parse(&body).sched;
        assert_eq!(defaults.codex_move_mode(false), AgentAllocation::DryRun);
        assert_eq!(defaults.codex_move_mode(true), AgentAllocation::Live);
        for (word, want) in [("live", AgentAllocation::Live), ("DryRun", AgentAllocation::DryRun), ("off", AgentAllocation::Off), ("on", AgentAllocation::Off)] {
            let body = format!("codex.allocation = {word}\n");
            let s = parse(&body);
            assert_eq!(s.sched.codex, want, "{word}");
            assert!(s.sched.overrides.is_empty(), "not a numeric override");
            let rewritten = parse(&render(&s, &body));
            assert_eq!(rewritten.sched.codex_move_mode(false), want, "{word} after a rewrite");
            assert_eq!(rewritten.sched.codex_move_mode(true), want, "{word} after a refusal");
        }
        assert_eq!(value_of(&parse("codex.allocation = live\n"), "codex.allocation"), "live");
    }

    /// The moves off the wrong kind of room are only logged unless the
    /// file says `live`, and a rewrite keeps the word.
    #[test]
    fn value_moves_are_a_dry_run_unless_written_live() {
        assert_eq!(Settings::default().sched.value_moves, AgentAllocation::DryRun);
        for (word, want) in [("live", AgentAllocation::Live), ("dryrun", AgentAllocation::DryRun), ("off", AgentAllocation::Off), ("on", AgentAllocation::Off)] {
            let body = format!("sched.value_moves = {word}\n");
            let s = parse(&body);
            assert_eq!(s.sched.value_moves, want, "{word}");
            assert!(s.sched.overrides.is_empty(), "not a numeric override");
            assert_eq!(parse(&render(&s, &body)).sched.value_moves, want, "{word} after a rewrite");
        }
        assert_eq!(value_of(&parse("sched.value_moves = live\n"), "sched.value_moves"), "live");
    }

    /// The ladder's cap and a person's rollback are read as written,
    /// are not numeric overrides, and survive a rewrite verbatim.
    #[test]
    fn ladder_max_and_gate_rollback_are_read_and_kept_by_a_rewrite() {
        assert_eq!((Settings::default().sched.ladder_max, Settings::default().sched.gate_rollback), (None, None));
        let body = "sched.ladder_max = B\nsched.gate_rollback = 1764500000 hold_at_b extra\nsched.gate_reset = 1764400000\n";
        let s = parse(body);
        assert_eq!(s.sched.ladder_max.as_deref(), Some("b"));
        assert_eq!(s.sched.gate_rollback, Some((1_764_500_000, "hold_at_b".to_string())));
        assert_eq!(s.sched.overrides, vec![("gate_reset".to_string(), 1_764_400_000.0)], "only the reset is a number");
        let out = render(&s, body);
        assert!(out.starts_with(body), "{out}");
        assert_eq!(parse(&out).sched, s.sched);
        let bare = parse("sched.gate_rollback = 1764500000\n");
        assert_eq!(bare.sched.gate_rollback, Some((1_764_500_000, String::new())), "the word may be left out");
        assert_eq!(parse("sched.gate_rollback = soon hold\n").sched.gate_rollback, None, "no stamp, no rollback");
        let long = parse(&format!("sched.ladder_max = {}\n", "x".repeat(100)));
        assert_eq!(long.sched.ladder_max.map(|w| w.len()), Some(32));
    }
}
