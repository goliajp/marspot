//! A made-up day of Claude panes and account readings for the allocation
//! fixture, from a seed: eight accounts read every few minutes, a dozen
//! panes busy and resting by the hour of the day, their use charged to
//! the account they are on.  Two accounts start nearly spent so busy
//! panes are refused, three renew during the day, one reads no Fable
//! share for its first hours, one pane is moved by hand and others are
//! born and end.  Rows are `at kind fields…` as the harness reads them.

const DAY: i64 = 86_400;
const H: i64 = 3600;
const TICK: i64 = 15;
const CELL: i64 = 300;

type Rows = Vec<(i64, String)>;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: i64) -> i64 {
        (self.next() % n as u64) as i64
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

struct Account {
    week: f64,
    fable: f64,
    renews: i64,
    fable_from: i64,
    next_read: i64,
}

/// One pane: when it is born and ends, its class word, how busy it is,
/// its points per busy cell and its Fable share.
struct Spec {
    sid: u64,
    born: i64,
    ends: i64,
    class: &'static str,
    busy: f64,
    rate: f64,
    fable: f64,
}

struct Pane {
    spec: Spec,
    acct: u8,
    busy: bool,
    flip: i64,
    busy_s: i64,
}

/// A pane moved by hand off a nearly spent account: which, when, to.
const MOVED: (u64, i64, u8) = (103, 9 * H + 30 * 60, 6);

/// How busy the day is at second `s` after midnight: quiet at night.
fn hour_load(s: i64) -> f64 {
    match s / H {
        0..=5 => 0.25,
        6..=8 => 0.7,
        9..=17 => 1.0,
        18..=20 => 0.8,
        _ => 0.5,
    }
}

fn round2(x: f64) -> String {
    format!("{:.2}", x.clamp(0.0, 1.0))
}

fn accounts(start: i64) -> Vec<Account> {
    let init: [(f64, f64, i64, i64); 8] = [(0.10, 0.20, 3 * DAY, 0), (0.96, 0.98, 9 * H, 0), (0.55, 0.40, 16 * H, 0), (0.30, 0.15, 4 * DAY, 6 * H), (0.80, 0.90, 5 * DAY, 0), (0.20, 0.10, 6 * DAY, 0), (0.45, 0.60, 2 * DAY, 0), (0.975, 0.50, 20 * H, 0)];
    init.iter().map(|&(week, fable, renews, fable_from)| Account { week, fable, renews: start + renews, fable_from: start + fable_from, next_read: start + 60 }).collect()
}

fn panes(start: i64) -> Vec<Pane> {
    let specs = [
        (101, 0, DAY, 1, "fable", 0.6, 0.30, 0.6),
        (102, 0, DAY, 2, "fable", 0.5, 0.20, 0.7),
        (103, 0, DAY, 2, "plain", 0.4, 0.15, 0.0),
        (104, 0, 14 * H, 3, "-", 0.5, 0.25, 0.3),
        (105, 2 * H, DAY, 4, "fable", 0.7, 0.20, 0.5),
        (106, 0, DAY, 5, "plain", 0.3, 0.10, 0.1),
        (107, 7 * H, 19 * H, 6, "fable", 0.8, 0.35, 0.8),
        (108, 0, DAY, 7, "fable", 0.5, 0.25, 0.6),
        (109, 0, DAY, 8, "plain", 0.6, 0.20, 0.2),
        (110, 11 * H, DAY, 1, "-", 0.4, 0.15, 0.4),
        (111, 3 * H, 9 * H, 3, "fable", 0.9, 0.40, 0.9),
        (112, 15 * H, DAY, 6, "plain", 0.5, 0.20, 0.0),
    ];
    specs.iter().map(|&(sid, born, ends, acct, class, busy, rate, fable)| Pane { spec: Spec { sid, born: start + born, ends: start + ends, class, busy, rate, fable }, acct, busy: false, flip: start + born, busy_s: 0 }).collect()
}

impl Pane {
    fn tick(&mut self, t: i64, start: i64, r: &mut Rng, rows: &mut Rows) {
        let s = &self.spec;
        if t == s.born || (t > s.born && t < s.ends && (t - start) % (2 * H) == 0) {
            let class = if t == s.born && s.class == "-" { "-" } else if s.class == "-" { "plain" } else { s.class };
            rows.push((t, format!("pane\t{}\t{}\t{class}", s.sid, self.acct)));
        }
        if s.sid == MOVED.0 && t == start + MOVED.1 {
            self.acct = MOVED.2;
            rows.push((t, format!("pane\t{}\t{}\t{}", s.sid, self.acct, s.class)));
        }
        if t == s.ends && s.ends < start + DAY {
            rows.push((t, format!("end\t{}", s.sid)));
        }
        if t < s.born || t >= s.ends {
            return;
        }
        if t >= self.flip {
            self.busy = !self.busy;
            let load = hour_load(t - start) * s.busy;
            let mean = if self.busy { 60.0 + 900.0 * load } else { 60.0 + 1500.0 * (1.0 - load) };
            self.flip = t + TICK + (mean * 2.0 * r.unit()) as i64 / TICK * TICK;
            rows.push((t + r.below(TICK), format!("turn\t{}\t{}", s.sid, if self.busy { "busy" } else { "rest" })));
        }
        if self.busy {
            self.busy_s += TICK;
        }
    }

    /// The cell's use, charged to the account the pane is on unless it is spent.
    fn charge(&mut self, t: i64, a: &mut Account, r: &mut Rng, rows: &mut Rows) {
        let pts = self.spec.rate * self.busy_s as f64 / CELL as f64 * (0.5 + r.unit());
        self.busy_s = 0;
        if a.week >= 1.0 {
            return;
        }
        let (fable, other) = (pts * self.spec.fable, pts * (1.0 - self.spec.fable));
        if fable > 0.0 {
            rows.push((t, format!("use\t{}\tfable\t{fable:.4}", self.spec.sid)));
        }
        if other > 0.0 {
            rows.push((t, format!("use\t{}\tother\t{other:.4}", self.spec.sid)));
        }
        a.week = (a.week + pts / 100.0).min(1.0);
        a.fable = (a.fable + 2.0 * fable / 100.0).min(1.0);
    }
}

impl Account {
    fn tick(&mut self, profile: usize, t: i64, r: &mut Rng, rows: &mut Rows) {
        if t >= self.renews {
            (self.week, self.fable) = (0.0, 0.0);
            self.renews += 7 * DAY;
        }
        if t >= self.next_read {
            let fable = if t < self.fable_from { "-".to_string() } else { round2(self.fable) };
            let open = u8::from(self.week < 1.0);
            rows.push((t + 5 + r.below(10), format!("acct\t{profile}\t{}\t{fable}\t{}\t{}\t{open}\t{t}", round2(self.week), self.renews, self.renews)));
            self.next_read = t + 240 + r.below(120) / TICK * TICK;
        }
    }
}

/// The day from `start`, as fixture text.
pub(super) fn day(seed: u64, start: i64) -> String {
    let mut r = Rng(seed | 1);
    let (mut accounts, mut panes) = (accounts(start), panes(start));
    let mut rows = Rows::new();
    let mut t = start;
    while t <= start + DAY {
        for p in panes.iter_mut() {
            p.tick(t, start, &mut r, &mut rows);
        }
        if t > start && (t - start) % CELL == 0 {
            for p in panes.iter_mut().filter(|p| p.busy_s > 0) {
                p.charge(t, &mut accounts[usize::from(p.acct - 1)], &mut r, &mut rows);
            }
        }
        for (k, a) in accounts.iter_mut().enumerate() {
            a.tick(k + 1, t, &mut r, &mut rows);
        }
        t += TICK;
    }
    // stable: the rows of one second keep the order they were made in
    marspot_sort::by_key(&mut rows, |(at, _)| *at);
    let mut out = String::from("# at\tkind\tfields: acct id week fable week_renews fable_renews open measured_at | pane sid acct class | end sid | use sid class pts | turn sid state\n");
    for (at, line) in rows {
        out.push_str(&format!("{at}\t{line}\n"));
    }
    out
}
