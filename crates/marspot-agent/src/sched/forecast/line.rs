//! The forecast as log lines, speeds in points an hour.
//!
//! The log caps a line at 480 bytes, so the text is cut at spaces into
//! parts of at most `PART_MAX` bytes, each led by `part=k/n`; the parts'
//! words joined with spaces give the whole text back.

use std::fmt::Write;

use super::{Band, BandFrom, Forecast, Source};

const CLASS: [&str; 2] = ["fable", "other"];
/// One part's length at most, bytes: the log's 480 less its timestamp,
/// level, component, pid, thread and tag, with room to spare.
pub const PART_MAX: usize = 340;

fn pts(w: f64) -> String {
    format!("{:.2}", w * 100.0)
}

fn opt(v: Option<f64>) -> String {
    v.map_or_else(|| "-".into(), pts)
}

fn band(b: &Band) -> String {
    let from = match b.from {
        BandFrom::Default => "default",
        BandFrom::Measured => "measured",
    };
    let widened = if b.widened { ",widened" } else { "" };
    format!("{:.2}-{:.2}({from}{widened},{}/{})", b.lo, b.hi, b.covered, b.pairs)
}

fn source(s: Source) -> &'static str {
    match s {
        Source::Pane => "pane",
        Source::Fleet => "fleet",
        Source::Nothing => "none",
    }
}

/// One pane's rates as a `sched.forecast` part carries them, weeks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Logged {
    pub sid: u64,
    pub counts: bool,
    pub day: [f64; 2],
    pub short: [f64; 2],
    pub clean_per_h: f64,
    pub background_s: Option<u32>,
}

impl Forecast {
    /// `sched.forecast`: per class the fleet level, band, `A_hi` and
    /// time-of-day test, the pane band; the fleet's clean-rest rate and
    /// background length; how many helper agents, then each as
    /// `helper=agent:p75s/finished`; then every live pane as
    /// `sid=day/day/short/short/clean/background:source`, restricted
    /// first, speeds to a ten-thousandth of a point an hour, `:young`
    /// for one that does not count yet.  Split into parts.
    pub fn lines(&self) -> Vec<String> {
        let mut s = String::new();
        for (c, name) in CLASS.iter().enumerate() {
            let f = &self.fleet[c];
            let t = &f.time_of_day;
            let tod = if t.on { "on" } else { "off" };
            let _ = write!(
                s,
                "{name}=level:{} band:{} a_hi:{} tod:{tod}({:.2}/{:.2},n{}) pane_band:{} ",
                opt(f.level),
                band(&f.band),
                opt(f.a_hi),
                t.mae_profile * 100.0,
                t.mae_day * 100.0,
                t.origins,
                band(&self.pane_band[c]),
            );
        }
        let clean = self.clean_per_h_fleet.map_or_else(|| "-".into(), |r| format!("{r:.2}"));
        let bg = self.background_s_fleet.map_or_else(|| "-".into(), |b| b.to_string());
        // one word a helper agent: up to `AGENTS_CAP` of them joined in one
        // word would not fit a part
        let _ = write!(s, "clean_per_h={clean} background_s={bg} helpers={}", self.helpers.len());
        for h in &self.helpers {
            let _ = write!(s, " helper={}:{}s/{}", h.agent, h.p75_s, h.finished);
        }
        let counted = self.panes.iter().filter(|p| p.counts).count();
        let _ = write!(s, " panes={}/{counted}", self.panes.len());
        let p4 = |w: f64| format!("{:.4}", w * 100.0);
        for p in &self.panes {
            let bg = p.background_s.map_or_else(|| "-".into(), |b| b.to_string());
            let _ = write!(s, " {}={}/{}/{}/{}/{:.4}/{bg}:{}", p.sid, p4(p.day[0]), p4(p.day[1]), p4(p.short[0]), p4(p.short[1]), p.clean_per_h, source(p.clean_from));
            s.push_str(if p.counts { "" } else { ":young" });
        }
        parts(&s)
    }
}

/// `text` cut at spaces into parts of at most `PART_MAX` bytes with
/// their `part=k/n` lead.  A word longer than a part's room (none the
/// forecast writes at sizes it can reach) is cut between characters,
/// so it reads back as pieces rather than losing the parts after it.
fn parts(text: &str) -> Vec<String> {
    // the lead is at most this long while there are under a thousand parts
    let room = PART_MAX - "part=999/999 ".len();
    let mut bodies: Vec<String> = vec![String::new()];
    for w in text.split(' ').flat_map(|w| pieces(w, room)) {
        let last = bodies.last_mut().expect("one body at least");
        if !last.is_empty() && last.len() + 1 + w.len() > room {
            bodies.push(w.to_string());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(w);
        }
    }
    let n = bodies.len();
    bodies.into_iter().enumerate().map(|(k, b)| format!("part={}/{n} {b}", k + 1)).collect()
}

/// `w` in pieces of at most `room` bytes, cut between characters.
fn pieces(mut w: &str, room: usize) -> Vec<&str> {
    let mut out = Vec::new();
    while w.len() > room {
        let mut cut = room;
        while !w.is_char_boundary(cut) {
            cut -= 1;
        }
        out.push(&w[..cut]);
        w = &w[cut..];
    }
    out.push(w);
    out
}

/// Every pane the parts of one `sched.forecast` carry, in their order.
pub fn panes<'a>(parts: impl IntoIterator<Item = &'a str>) -> Vec<Logged> {
    let words = parts.into_iter().flat_map(|l| l.split(' ').skip(1));
    words.filter_map(pane).collect()
}

fn pane(w: &str) -> Option<Logged> {
    let (sid, rest) = w.split_once('=')?;
    let sid = sid.parse().ok()?;
    let mut tail = rest.split(':');
    let nums: Vec<&str> = tail.next()?.split('/').collect();
    let [d0, d1, s0, s1, clean, bg] = nums.as_slice() else { return None };
    tail.next()?;
    let pt = |x: &str| x.parse::<f64>().ok().map(|v| v / 100.0);
    Some(Logged {
        sid,
        counts: tail.next() != Some("young"),
        day: [pt(d0)?, pt(d1)?],
        short: [pt(s0)?, pt(s1)?],
        clean_per_h: clean.parse().ok()?,
        background_s: if *bg == "-" { None } else { Some(bg.parse().ok()?) },
    })
}
