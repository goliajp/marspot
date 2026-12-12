//! Everything one decision about one pane reads, as one line of text,
//! so a logged would-move can be fed back to the same pure functions
//! and must come out the same.
//!
//! `key=value` words separated by spaces; numbers as Rust prints an
//! `f64`, which reads back to the same bits.  Accounts are
//! `id:R:f:T:T_F:open:stale`, then `:left:renews:full` of a five-hour
//! window where it has one, and loads `restricted:plain`, each list
//! joined by `;`.  A pane's two speeds are `a=` and `b=`; a line without
//! them reads the whole `rate` under its class.  Words it does not know
//! are skipped.  Reading a line
//! back is for the replay of a dry run and its tests; the shell only
//! writes them.

use super::choose::{Mover, pick};
use super::plan::Plan;
use super::plan::plan;
use super::rest::{RestMove, Resting, rest_move};
use super::waste::{self, Params};
use super::{Class, FiveHour, Load, Quant};

/// Why a pane would move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Its account cannot answer it: rule (a), or (c) for a helper.
    Out,
    /// Its account will not last two hours.
    LeaveEarly,
    /// A plain pane: what only it may use on its account will not last
    /// two hours.
    UOut,
    /// Supply exceeds demand and the plan wants it elsewhere.
    Plan,
    /// Demand exceeds supply and a restricted window would lapse unused.
    Rescue,
    /// A resting pane: moving it lowers the expected waste by more than
    /// the move costs (`waste`).
    Waste,
    /// A `Waste` move whose target, without it, leaves week to lapse at
    /// its next renewal: what it saves is that week.  Made at a turn
    /// boundary with nothing running in the background.
    LapseBoundary,
    /// The same move made between turns while background work runs,
    /// which the restart ends: made only when the week it saves beats
    /// the rewrite (`lapse::pays`).
    LapseInflight,
    /// A pane that has written no turn end for an hour, moved in the
    /// middle of its turn to an account whose week would lapse: made
    /// only when that week beats the rewrite and the turn cut.
    LapseWorking,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Why::Out => "out",
            Why::LeaveEarly => "leave_early",
            Why::UOut => "u_out",
            Why::Plan => "plan",
            Why::Rescue => "rescue",
            Why::Waste => "waste",
            Why::LapseBoundary => "lapse-boundary",
            Why::LapseInflight => "lapse-inflight",
            Why::LapseWorking => "lapse-working",
        }
    }

    pub const ALL: [Why; 9] = [Why::Out, Why::LeaveEarly, Why::UOut, Why::Plan, Why::Rescue, Why::Waste, Why::LapseBoundary, Why::LapseInflight, Why::LapseWorking];

    /// A move of the one objective (`waste`), whatever it saves.
    pub fn by_waste(self) -> bool {
        matches!(self, Why::Waste | Why::LapseBoundary | Why::LapseInflight | Why::LapseWorking)
    }

    /// A move onto week that would lapse, at whatever point of the turn.
    pub fn lapse(self) -> bool {
        matches!(self, Why::LapseBoundary | Why::LapseInflight | Why::LapseWorking)
    }

    /// This move agrees with one logged as `logged`: a `waste` logged
    /// before lapse was told apart is any move of the objective; a
    /// lapse move, logged as `lapse` before the point of the turn was
    /// told apart or with its point, is any lapse move, the point being
    /// read at the desk and not from the inputs; any other word only
    /// itself.
    pub fn agrees(self, logged: &str) -> bool {
        self.word() == logged || (logged == "waste" && self.by_waste()) || (self.lapse() && Why::from_word(logged).is_some_and(Why::lapse))
    }

    /// The same move as a logged one when the inputs were rebuilt rather
    /// than read back: near the lapse threshold rebuilt loads can flip
    /// waste and lapse either way, and both act alike.
    pub fn same_move(self, logged: &str) -> bool {
        self.agrees(logged) || (self.by_waste() && Why::from_word(logged).is_some_and(Why::by_waste))
    }

    /// The reason `w` names; `lapse`, written before the point of the
    /// turn was told apart, is a move at a turn boundary.  The planner's
    /// order that averts a refusal (`clock::EXEMPT_ORDER`) is a plan
    /// move: only the fleet's day leaves it out, the hourly band and the
    /// pane's week count it.
    pub fn from_word(w: &str) -> Option<Why> {
        if w == "lapse" {
            return Some(Why::LapseBoundary);
        }
        if w == crate::sched::drive::clock::EXEMPT_ORDER {
            return Some(Why::Plan);
        }
        Why::ALL.into_iter().find(|y| y.word() == w)
    }

    /// A move of a resting pane, which the weekly limit counts.
    pub fn resting(self) -> bool {
        self != Why::Out
    }
}

/// Which rule decides: the bands of the plan, or the one objective of
/// `waste` with its weights, which also reads the resting moves of the
/// last day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    Bands,
    Waste { moves_day: usize, params: Params },
}

impl Rule {
    /// The one objective with the weights in force.
    pub fn waste(moves_day: usize) -> Rule {
        Rule::Waste { moves_day, params: waste::PARAMS }
    }

    /// The weights a choice outside `decide_by` (a badge click, leaving
    /// early, a helper's model) is made with.
    pub fn params(self) -> Params {
        match self {
            Rule::Waste { params, .. } => params,
            Rule::Bands => waste::PARAMS,
        }
    }

    /// The words a logged line carries after `Inputs::encode` so its
    /// replay uses the same rule and weights; none for the bands.
    pub fn words(self) -> String {
        match self {
            Rule::Bands => String::new(),
            Rule::Waste { moves_day, params: p } => {
                format!(" rule=waste day={moves_day} lambda={} margin={} per_day={} stay={}", p.lambda, p.margin, p.per_day, p.stay_h)
            }
        }
    }

    pub fn of_line(line: &str) -> Rule {
        let get = |k: &str| line.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
        let num = |k: &str, or: f64| get(k).and_then(|v| v.parse().ok()).unwrap_or(or);
        let d = waste::PARAMS;
        match get("rule") {
            // weights a line does not carry are the ones in force
            Some("waste") => Rule::Waste {
                moves_day: get("day").and_then(|d| d.parse().ok()).unwrap_or(0),
                params: Params {
                    lambda: num("lambda", d.lambda),
                    margin: num("margin", d.margin),
                    per_day: get("per_day").and_then(|v| v.parse().ok()).unwrap_or(d.per_day),
                    stay_h: num("stay", d.stay_h),
                },
            },
            _ => Rule::Bands,
        }
    }
}

/// What kind of decision, with what only that kind reads.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Must move; `loads` leave the pane out.
    Out { horizon_h: f64 },
    /// A new helper, on no account yet: no account is left out.
    New { horizon_h: f64 },
    /// Resting; `loads` count the pane.
    Rest {
        keeper: bool,
        since_move_h: Option<f64>,
        left: Vec<(u8, f64)>,
        band_last_hour: usize,
        demand: f64,
        stale_feed: bool,
        speed_known: bool,
        keeps_restricted: bool,
        moves_week: usize,
    },
    /// In a turn with no turn end for `since_boundary_h` hours; `loads`
    /// count the pane.  Only a move onto week that would lapse is
    /// decided for it (`lapse::busy`).
    Busy {
        since_boundary_h: f64,
        since_move_h: Option<f64>,
        left: Vec<(u8, f64)>,
        band_last_hour: usize,
        stale_feed: bool,
        keeps_restricted: bool,
        moves_week: usize,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    pub accounts: Vec<Quant>,
    pub b_f: f64,
    pub b_n: f64,
    pub kappa: Option<f64>,
    pub loads: Vec<Load>,
    pub mover: Mover,
    pub here: u8,
    pub kind: Kind,
}

impl Inputs {
    pub fn plan(&self) -> Plan {
        plan(&self.accounts, self.b_f, self.b_n, self.kappa)
    }

    /// The decision, given the plan these inputs give.
    pub fn decide(&self, plan: &Plan) -> Option<(u8, Why)> {
        match &self.kind {
            Kind::Out { horizon_h } => pick(&self.accounts, plan, &self.loads, self.mover, Some(self.here), *horizon_h).map(|t| (t, Why::Out)),
            Kind::New { horizon_h } => pick(&self.accounts, plan, &self.loads, self.mover, None, *horizon_h).map(|t| (t, Why::Out)),
            Kind::Rest { keeper, since_move_h, left, band_last_hour, demand, stale_feed, speed_known, keeps_restricted, moves_week } => {
                let r = Resting {
                    here: self.here,
                    mover: self.mover,
                    loads: &self.loads,
                    keeper: *keeper,
                    since_move_h: *since_move_h,
                    left,
                    band_last_hour: *band_last_hour,
                    demand: *demand,
                    stale_feed: *stale_feed,
                    speed_known: *speed_known,
                    keeps_restricted: *keeps_restricted,
                    moves_week: *moves_week,
                };
                match rest_move(&self.accounts, plan, &r)? {
                    RestMove::LeaveEarly(t) => Some((t, Why::LeaveEarly)),
                    RestMove::UOut(t) => Some((t, Why::UOut)),
                    RestMove::Band(t) => Some((t, Why::Plan)),
                    RestMove::Rescue(t) => Some((t, Why::Rescue)),
                }
            }
            // the bands never move a pane in its turn
            Kind::Busy { .. } => None,
        }
    }

    /// The decision under `rule`.
    pub fn decide_by(&self, plan: &Plan, rule: Rule) -> Option<(u8, Why)> {
        match rule {
            Rule::Bands => self.decide(plan),
            Rule::Waste { moves_day, params } => waste::decide(&self.accounts, &self.loads, self.mover, self.here, self.kappa, &self.kind, moves_day, &params),
        }
    }

    pub fn encode(&self) -> String {
        let b = |x: bool| u8::from(x);
        let acc: Vec<String> = self
            .accounts
            .iter()
            .map(|q| {
                let five = q.five.map_or_else(String::new, |w| format!(":{}:{}:{}", w.left, w.renews_h, w.full));
                format!("{}:{}:{}:{}:{}:{}:{}{five}", q.id, q.r, q.f, q.t, q.tf, b(q.open), b(q.stale))
            })
            .collect();
        let loads: Vec<String> = self.loads.iter().map(|l| format!("{}:{}", l.restricted, l.plain)).collect();
        let class = if self.mover.class == Class::Restricted { "restricted" } else { "plain" };
        let kappa = self.kappa.map_or_else(|| "-".to_string(), |k| k.to_string());
        let tokens = self.mover.tokens.map_or_else(String::new, |t| format!(" tokens={t}"));
        let split = self.mover.fable.map_or_else(String::new, |_| format!(" a={} b={}", self.mover.a(), self.mover.b()));
        let mut s = format!(
            "here={} class={class} rate={}{split}{tokens} kappa={kappa} bf={} bn={} acc={} loads={}",
            self.here,
            self.mover.rate,
            self.b_f,
            self.b_n,
            acc.join(";"),
            loads.join(";")
        );
        match &self.kind {
            Kind::Out { horizon_h } => s.push_str(&format!(" kind=out horizon={horizon_h}")),
            Kind::New { horizon_h } => s.push_str(&format!(" kind=new horizon={horizon_h}")),
            Kind::Rest { keeper, since_move_h, left, band_last_hour, demand, stale_feed, speed_known, keeps_restricted, moves_week } => {
                let since = since_move_h.map_or_else(|| "-".to_string(), |h| h.to_string());
                let left: Vec<String> = left.iter().map(|(id, h)| format!("{id}:{h}")).collect();
                s.push_str(&format!(
                    " kind=rest keeper={} since={since} left={} band={band_last_hour} demand={demand} stale_feed={} known={} keeps={} week={moves_week}",
                    b(*keeper),
                    left.join(";"),
                    b(*stale_feed),
                    b(*speed_known),
                    b(*keeps_restricted)
                ));
            }
            Kind::Busy { since_boundary_h, since_move_h, left, band_last_hour, stale_feed, keeps_restricted, moves_week } => {
                let since = since_move_h.map_or_else(|| "-".to_string(), |h| h.to_string());
                let left: Vec<String> = left.iter().map(|(id, h)| format!("{id}:{h}")).collect();
                s.push_str(&format!(
                    " kind=busy turn_h={since_boundary_h} since={since} left={} band={band_last_hour} stale_feed={} keeps={} week={moves_week}",
                    left.join(";"),
                    b(*stale_feed),
                    b(*keeps_restricted)
                ));
            }
        }
        s
    }

    pub fn decode(line: &str) -> Option<Inputs> {
        let get = |k: &str| line.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
        let num = |k: &str| get(k)?.parse::<f64>().ok();
        let flag = |k: &str| Some(get(k)? == "1");
        let list = |k: &str| get(k).map(|v| v.split(';').filter(|x| !x.is_empty()).map(|x| x.split(':').collect::<Vec<_>>()).collect::<Vec<_>>());
        let accounts = list("acc")?.into_iter().map(|f| quant(&f)).collect::<Option<Vec<_>>>()?;
        let loads = list("loads")?
            .into_iter()
            .map(|f| Some(Load { restricted: f.first()?.parse().ok()?, plain: f.get(1)?.parse().ok()? }))
            .collect::<Option<Vec<_>>>()?;
        let class = if get("class")? == "restricted" { Class::Restricted } else { Class::Plain };
        let kappa = match get("kappa")? {
            "-" => None,
            k => Some(k.parse().ok()?),
        };
        let since_move_h = || match get("since")? {
            "-" => Some(None),
            h => Some(Some(h.parse().ok()?)),
        };
        let left = || list("left")?.into_iter().map(|f| Some((f.first()?.parse().ok()?, f.get(1)?.parse().ok()?))).collect::<Option<Vec<_>>>();
        let kind = match get("kind")? {
            "out" => Kind::Out { horizon_h: num("horizon")? },
            "new" => Kind::New { horizon_h: num("horizon")? },
            "busy" => Kind::Busy {
                since_boundary_h: num("turn_h")?,
                since_move_h: since_move_h()?,
                left: left()?,
                band_last_hour: get("band")?.parse().ok()?,
                stale_feed: flag("stale_feed")?,
                keeps_restricted: flag("keeps")?,
                moves_week: get("week")?.parse().ok()?,
            },
            _ => Kind::Rest {
                keeper: flag("keeper")?,
                since_move_h: since_move_h()?,
                left: left()?,
                band_last_hour: get("band")?.parse().ok()?,
                demand: num("demand")?,
                stale_feed: flag("stale_feed")?,
                speed_known: flag("known")?,
                keeps_restricted: flag("keeps")?,
                // lines written before the weekly count read as none
                moves_week: get("week").map_or(Some(0), |w| w.parse().ok())?,
            },
        };
        Some(Inputs { accounts, b_f: num("bf")?, b_n: num("bn")?, kappa, loads, mover: Mover { class, rate: num("rate")?, tokens: get("tokens").and_then(|t| t.parse().ok()), fable: num("a") }, here: get("here")?.parse().ok()?, kind })
    }
}

fn quant(f: &[&str]) -> Option<Quant> {
    let n = |i: usize| f.get(i)?.parse::<f64>().ok();
    let b = |i: usize| Some(*f.get(i)? == "1");
    // lines written before five-hour windows were read carry none
    let five = match f.len() {
        7 => None,
        _ => Some(FiveHour { left: n(7)?, renews_h: n(8)?, full: n(9)? }),
    };
    Some(Quant { id: f.first()?.parse().ok()?, r: n(1)?, f: n(2)?, t: n(3)?, tf: n(4)?, open: b(5)?, stale: b(6)?, window_unread: false, five })
}

/// What a logged line's inputs decide, read back and run again.
pub fn replay(line: &str) -> Option<Option<(u8, Why)>> {
    let i = Inputs::decode(line)?;
    Some(i.decide_by(&i.plan(), Rule::of_line(line)))
}
