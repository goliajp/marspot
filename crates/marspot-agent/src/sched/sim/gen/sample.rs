//! Empirical distributions and the hour-of-week table of birth rates.

use super::rng::Stream;

/// Recorded values, drawn from as they are: no fitted shape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Empirical(Vec<f64>);

impl Empirical {
    pub fn new(mut v: Vec<f64>) -> Empirical {
        v.retain(|x| x.is_finite());
        marspot_sort::by(&mut v, |a, b| a.total_cmp(b));
        Empirical(v)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn values(&self) -> &[f64] {
        &self.0
    }

    /// One recorded value at random; none when nothing was recorded.
    pub fn draw(&self, s: &mut Stream) -> Option<f64> {
        (!self.0.is_empty()).then(|| self.0[s.below(self.0.len())])
    }

    /// The `q` quantile by the nearest rank below.
    pub fn quantile(&self, q: f64) -> Option<f64> {
        quantile(&self.0, q)
    }
}

/// The `q` quantile of sorted `v`, linear between ranks.
pub fn quantile(v: &[f64], q: f64) -> Option<f64> {
    let n = v.len();
    if n == 0 {
        return None;
    }
    let pos = q.clamp(0.0, 1.0) * (n - 1) as f64;
    let (lo, frac) = (pos.floor() as usize, pos - pos.floor());
    let hi = (lo + 1).min(n - 1);
    Some(v[lo] + (v[hi] - v[lo]) * frac)
}

pub const HOURS_OF_WEEK: usize = 168;
/// A day is cut in this many parts of equal length.
pub const DAY_PARTS: usize = 4;
/// A cell with fewer events than this takes the rate of a wider cell.
/// A cell watched for fewer hours than this (fewer than this many
/// weeks) takes the rate of a wider cell.  Thinness is by hours watched,
/// not by events: choosing by events would keep the busy cells' own
/// rates and average the quiet ones away, biasing every rate upward.
pub const THIN_HOURS: f64 = 3.0;
/// The trace's clock is UTC; the day parts are of Japan's day.
const LOCAL_OFFSET: i64 = 9 * 3600;

/// The hour of the week of `at`, Monday 00:00 local time being 0.
pub fn hour_of_week(at: i64) -> usize {
    // 1970-01-01 was a Thursday, 72 hours after a Monday
    ((at + LOCAL_OFFSET).div_euclid(3600) + 72).rem_euclid(HOURS_OF_WEEK as i64) as usize
}

/// Events per hour in each hour of the week.  A cell watched for fewer
/// than `THIN_HOURS` hours takes the rate of its weekday's day part; a
/// day part watched for fewer than `THIN_HOURS` hours of each of its
/// hours takes the rate of that day part over the whole week, and a day
/// part never watched the rate over every hour watched.
#[derive(Clone, Debug, PartialEq)]
pub struct Rates(pub Vec<f64>);

impl Rates {
    /// From events and the hours each cell was watched.
    pub fn fit(events: &[f64; HOURS_OF_WEEK], watched: &[f64; HOURS_OF_WEEK]) -> Rates {
        let part_len = 24 / DAY_PARTS;
        let sum = |pick: &dyn Fn(usize) -> bool| -> (f64, f64) {
            (0..HOURS_OF_WEEK).filter(|h| pick(*h)).fold((0.0, 0.0), |a, h| (a.0 + events[h], a.1 + watched[h]))
        };
        let all = sum(&|_| true);
        let rate = |(e, w): (f64, f64)| if w > 0.0 { e / w } else { 0.0 };
        let rates = (0..HOURS_OF_WEEK)
            .map(|h| {
                let (day, part) = (h / 24, (h % 24) / part_len);
                let cell = sum(&|x| x == h);
                let day_part = sum(&|x| x / 24 == day && (x % 24) / part_len == part);
                let week = sum(&|x| (x % 24) / part_len == part);
                if cell.1 >= THIN_HOURS {
                    rate(cell)
                } else if day_part.1 >= THIN_HOURS * part_len as f64 {
                    rate(day_part)
                } else if week.1 > 0.0 {
                    rate(week)
                } else {
                    rate(all)
                }
            })
            .collect();
        Rates(rates)
    }

    pub fn at(&self, at: i64) -> f64 {
        self.0[hour_of_week(at)]
    }
}
