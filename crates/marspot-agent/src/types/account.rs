//! One agent account's resources as its adapter last read them: the
//! windows of its plan, the stored resets it can claim, and its paid
//! balance.  The resources belong to the account, not to the agent;
//! each adapter fills one `Account` per account from what it reads and
//! says what its provider's words mean, and the scheduler reads only
//! this.
//!
//! Everything here is a reading (a fact): anything not read stays
//! `None` or `Unknown`, never 0.  What is computed from readings (a
//! point's worth of balance, an hourly spend) is kept elsewhere.

use marspot_json::Value;

use super::reset::{Supply, WeekCut};
use super::wallet::{Cap, Lot, feed_num};

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    /// `claude`, `codex`, `gemini` or `kimi`.
    pub agent: &'static str,
    pub profile: u8,
    /// Accounts sharing one paid balance or one organisation carry the
    /// same value; `None` when each account is its own group.
    pub billing_group: Option<String>,
    pub windows: Vec<Window>,
    /// The stored resets; `None` when they were not read, which is not
    /// an account with none.
    pub grants: Option<Vec<Grant>>,
    /// `None` when no balance was read, which is not a balance of 0.
    pub wallet: Option<Wallet>,
    /// The provider turns the account away now, by its adapter's
    /// reading of what the provider said; `None` when nothing said.
    pub refusing: Option<bool>,
}

impl Account {
    /// The first window of `span` over `scope`.
    pub fn window(&self, span: Span, scope: &Scope) -> Option<&Window> {
        self.windows.iter().find(|w| w.span == span && w.scope == *scope)
    }

    /// What the stored resets bring back before they end, as of `now`;
    /// `usable_below_left` as [`Supply::usable_below_left`].  A claim the
    /// planner plans is supply from its claim time on; using it still
    /// waits for the user's confirmation while `sched.reset` is off.
    pub fn supply(&self, usable_below_left: Option<f64>, now: i64) -> Vec<Supply> {
        self.grants.iter().flatten().filter_map(|g| g.supply(usable_below_left, now)).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    FiveHour,
    Day,
    Week,
    Month,
    /// Any other length, in seconds.
    Other(i64),
}

impl Span {
    pub fn of_secs(s: i64) -> Span {
        match s {
            18_000 => Span::FiveHour,
            86_400 => Span::Day,
            604_800 => Span::Week,
            _ => Span::Other(s),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The whole account.
    All,
    /// One model or family, as the provider names it, lower case.
    Model(String),
}

/// A window inside another: using it uses the parent too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inside {
    /// The whole-account window of this span.
    pub parent: Span,
    /// How much of the parent a full use of this window takes; `None`
    /// when not known.
    pub kappa: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub span: Span,
    pub scope: Scope,
    /// Share used, 0..=1; `None` when there is no reading.  A renewal
    /// that has passed reads as `Some(0.0)`.
    pub used: Option<f64>,
    /// Unix seconds; `None` when not known.
    pub renews_at: Option<i64>,
    /// When the reading was made, unix seconds.
    pub observed_at: i64,
    pub inside: Option<Inside>,
}

/// What a stored reset brings back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brings {
    pub week: bool,
    /// The restricted window (a model's own cap).
    pub window: bool,
    /// What the restricted window used comes back to the week as well.
    pub gives_back_week: bool,
    pub week_cut: WeekCut,
}

/// One stored reset, or a batch sharing its terms.
#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub kind: String,
    pub brings: Brings,
    /// Using it moves the week's renewal to a week after the use.
    pub moves_week: bool,
    /// Usable only at the limit; `None` when the provider did not say.
    pub requires_limit: Option<bool>,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    /// How many are left; `None` when not said.
    pub left: Option<u32>,
}

impl Grant {
    /// What it brings back as supply as of `now`; none once it ended,
    /// with nothing left, or bringing back neither the week nor the
    /// restricted window.
    pub fn supply(&self, usable_below_left: Option<f64>, now: i64) -> Option<Supply> {
        let hours = |at: i64| (at - now) as f64 / 3600.0;
        let left = self.left.unwrap_or(1);
        let b = self.brings;
        if self.ends_at.is_some_and(|e| e <= now) || left == 0 || !(b.week || b.window) {
            return None;
        }
        Some(Supply {
            week: b.week,
            window: b.window,
            gives_back_week: b.gives_back_week,
            week_cut: b.week_cut,
            moves_week: self.moves_week,
            // not said is read as needing the limit, the stricter of the two
            requires_limit: self.requires_limit.unwrap_or(true),
            starts_h: self.starts_at.map_or(0.0, |s| hours(s).max(0.0)),
            ends_h: self.ends_at.map(hours),
            left,
            usable_below_left,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Credits,
    Usd,
    Cny,
    Unknown,
}

/// What the provider does with the balance once the plan's allowance
/// is used up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spend {
    /// Goes on and takes from the balance, asking no one.
    Auto,
    /// Stops and asks.
    Asks,
    /// Refuses.
    Off,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expiry {
    Unknown,
    Known(Vec<Lot>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpirySource {
    None,
    Api,
    Manual,
    Inferred,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wallet {
    /// Paying from the balance is switched on; `None` when not said.
    pub enabled: Option<bool>,
    pub unlimited: Option<bool>,
    pub balance: Option<f64>,
    pub unit: Unit,
    pub spend: Spend,
    pub lots: Expiry,
    pub expiry_source: ExpirySource,
    pub cap: Option<Cap>,
    /// How much balance one point of the plan's allowance is worth.
    pub per_point: Option<f64>,
    pub observed_at: i64,
}

impl Wallet {
    /// The `credits` object of a usage feed's account row, in the schema
    /// every feed shares; `None` when the row has none.  What the object
    /// leaves out stays unknown, except the unit and what happens once
    /// the allowance is used, which the adapter names as `unit` and
    /// `spend`; `row_at` is the reading's time when the object gives none.
    pub fn of_feed(credits: Option<&Value>, row_at: i64, unit: Unit, spend: Spend) -> Option<Wallet> {
        let c = credits.filter(|c| **c != Value::Null)?;
        let present = |k: &str| c.get(k).filter(|x| **x != Value::Null);
        Some(Wallet {
            enabled: c.get("enabled").and_then(Value::bool),
            unlimited: c.get("unlimited").and_then(Value::bool),
            balance: feed_num(c, "balance"),
            unit: c.str_at("unit").and_then(Unit::of_word).unwrap_or(unit),
            spend: c.str_at("spend").and_then(Spend::of_word).unwrap_or(spend),
            lots: present("lots").map_or(Expiry::Unknown, |l| Expiry::Known(l.arr().iter().filter_map(Lot::of_feed).collect())),
            expiry_source: c.str_at("expiry_source").and_then(ExpirySource::of_word).unwrap_or(ExpirySource::None),
            cap: present("cap").map(Cap::of_feed),
            per_point: None,
            observed_at: c.get("observed_at").and_then(Value::i64).unwrap_or(row_at),
        })
    }
}

/// One line for a log: each window as `span[/model]=used@renews`, the
/// balance, the stored resets left and whether it refuses; `-` for
/// anything not read.
impl std::fmt::Display for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let opt = |x: Option<String>| x.unwrap_or_else(|| "-".into());
        write!(f, "agent={} profile={}", self.agent, self.profile)?;
        for w in &self.windows {
            let span = match w.span {
                Span::FiveHour => "5h".to_string(),
                Span::Day => "day".into(),
                Span::Week => "week".into(),
                Span::Month => "month".into(),
                Span::Other(s) => format!("{s}s"),
            };
            let scope = match &w.scope {
                Scope::All => String::new(),
                Scope::Model(m) => format!("/{m}"),
            };
            write!(f, " {span}{scope}={}@{}", opt(w.used.map(|u| format!("{u:.3}"))), opt(w.renews_at.map(|r| r.to_string())))?;
        }
        let balance = self.wallet.as_ref().map(|w| opt(w.balance.map(|b| format!("{b:.2}"))));
        let left = self.grants.as_ref().map(|g| g.iter().map(|g| g.left.unwrap_or(1)).sum::<u32>().to_string());
        write!(f, " wallet={} resets={} refusing={}", opt(balance), opt(left), opt(self.refusing.map(|r| r.to_string())))
    }
}

impl Unit {
    pub fn of_word(w: &str) -> Option<Unit> {
        [("credits", Unit::Credits), ("usd", Unit::Usd), ("cny", Unit::Cny)].into_iter().find(|(k, _)| *k == w).map(|(_, u)| u)
    }
}

impl Spend {
    pub fn of_word(w: &str) -> Option<Spend> {
        [("auto", Spend::Auto), ("asks", Spend::Asks), ("off", Spend::Off)].into_iter().find(|(k, _)| *k == w).map(|(_, s)| s)
    }
}

impl ExpirySource {
    pub fn of_word(w: &str) -> Option<ExpirySource> {
        [("none", ExpirySource::None), ("api", ExpirySource::Api), ("manual", ExpirySource::Manual), ("inferred", ExpirySource::Inferred)]
            .into_iter()
            .find(|(k, _)| *k == w)
            .map(|(_, s)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn grant(brings: Brings) -> Grant {
        Grant { kind: "k".into(), brings, moves_week: false, requires_limit: None, starts_at: None, ends_at: None, left: None }
    }

    const WEEK: Brings = Brings { week: true, window: false, gives_back_week: false, week_cut: WeekCut::Nothing };

    #[test]
    fn a_grant_is_supply_until_it_ends_or_runs_out() {
        let g = Grant { starts_at: Some(NOW + 3_600), ends_at: Some(NOW + 7_200), left: Some(2), ..grant(WEEK) };
        let s = g.supply(Some(0.8), NOW).expect("live");
        assert_eq!((s.starts_h, s.ends_h, s.left, s.requires_limit, s.usable_below_left), (1.0, Some(2.0), 2, true, Some(0.8)));
        assert_eq!(Grant { ends_at: Some(NOW), ..g.clone() }.supply(None, NOW), None, "ended");
        assert_eq!(Grant { left: Some(0), ..g.clone() }.supply(None, NOW), None, "used up");
        let nothing = Brings { week: false, ..WEEK };
        assert_eq!(grant(nothing).supply(None, NOW), None, "brings back nothing counted");
        assert_eq!(grant(WEEK).supply(None, NOW).map(|s| s.left), Some(1), "left not said is one");
    }

    #[test]
    fn grants_not_read_give_no_supply_and_are_not_an_empty_list() {
        let a = Account { agent: "claude", profile: 1, billing_group: None, windows: Vec::new(), grants: None, wallet: None, refusing: None };
        assert!(a.supply(None, NOW).is_empty());
        assert_ne!(a.grants, Some(Vec::new()));
    }

    fn feed(text: &str) -> Option<Wallet> {
        let v = marspot_json::parse(text).unwrap();
        Wallet::of_feed(v.get("credits"), 100, Unit::Unknown, Spend::Unknown)
    }

    #[test]
    fn a_feed_credits_object_is_read_and_what_it_leaves_out_stays_unknown() {
        let w = feed(
            r#"{"credits":{"enabled":true,"unlimited":false,"balance":46434.4,"unit":"credits","spend":"auto","observed_at":90,
                "lots":[{"amount":62500,"expires_at":1790000000,"bound":"latest","seen_by":"rollout"}],"expiry_source":"inferred",
                "cap":{"reached":false,"limit":null,"remaining_percent":null,"reached_type":null}}}"#,
        );
        let lot = Lot { amount: 62500.0, expires_at: 1_790_000_000, bound: "latest".into(), seen_by: Some("rollout".into()) };
        let want = Wallet {
            enabled: Some(true),
            unlimited: Some(false),
            balance: Some(46434.4),
            unit: Unit::Credits,
            spend: Spend::Auto,
            lots: Expiry::Known(vec![lot]),
            expiry_source: ExpirySource::Inferred,
            cap: Some(Cap { reached: Some(false), ..Cap::default() }),
            per_point: None,
            observed_at: 90,
        };
        assert_eq!(w, Some(want));
        let bare = feed(r#"{"credits":{"enabled":false}}"#).unwrap();
        assert_eq!((bare.balance, bare.unit, bare.spend, bare.lots, bare.expiry_source, bare.observed_at), (None, Unit::Unknown, Spend::Unknown, Expiry::Unknown, ExpirySource::None, 100));
        assert_eq!(feed(r#"{"credits":{"balance":0}}"#).unwrap().balance, Some(0.0), "a balance of nothing is a reading");
        assert_eq!(feed(r#"{"credits":null}"#), None);
        assert_eq!(feed(r#"{}"#), None);
    }

    #[test]
    fn the_log_line_shows_what_is_read_and_a_dash_for_what_is_not() {
        let w = |span, scope, used, renews_at| Window { span, scope, used, renews_at, observed_at: NOW, inside: None };
        let mut a = Account {
            agent: "kimi",
            profile: 2,
            billing_group: None,
            windows: vec![w(Span::FiveHour, Scope::All, Some(0.12), Some(NOW)), w(Span::Day, Scope::Model("pro".into()), None, None)],
            grants: None,
            wallet: feed(r#"{"credits":{"balance":0}}"#),
            refusing: Some(false),
        };
        assert_eq!(a.to_string(), format!("agent=kimi profile=2 5h=0.120@{NOW} day/pro=-@- wallet=0.00 resets=- refusing=false"));
        a.grants = Some(vec![grant(WEEK), Grant { left: Some(3), ..grant(WEEK) }]);
        (a.windows, a.wallet, a.refusing) = (Vec::new(), None, None);
        assert_eq!(a.to_string(), "agent=kimi profile=2 wallet=- resets=4 refusing=-");
    }

    #[test]
    fn spans_and_words_read_what_is_known_and_nothing_else() {
        assert_eq!([18_000, 86_400, 604_800, 2_592_000].map(Span::of_secs), [Span::FiveHour, Span::Day, Span::Week, Span::Other(2_592_000)]);
        assert_eq!(Unit::of_word("usd"), Some(Unit::Usd));
        assert_eq!(Unit::of_word("yen"), None);
        assert_eq!(Spend::of_word("asks"), Some(Spend::Asks));
        assert_eq!(ExpirySource::of_word("inferred"), Some(ExpirySource::Inferred));
        assert_eq!(ExpirySource::of_word(""), None);
    }
}
