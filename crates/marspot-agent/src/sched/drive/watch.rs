//! The switches a pass hands the executor, and the small text and
//! digest helpers of a pass.

use std::hash::{Hash, Hasher};

use crate::sched::calib::Closed;
use crate::sched::level2::exec::{Deadlines, Watched};
use crate::sched::level2::standing::Ended;
use crate::sched::level2::{Input, Plan};

/// Float noise in hours times 3600, seconds.
const AT_NOISE_S: f64 = 1e-6;

/// One committed switch whose window the last pass left open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Watch {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub w: Watched,
}

/// The committed first switches of `plan` that the executor watches, in
/// absolute time, at most `cap`, with what each pane's input says of it
/// and each committed one's deadline held; a stale held deadline dropped
/// is logged.  A pane whose switch the same pass `ended` is pinned by it
/// after its input was built: a switch the pass still plans for it is
/// moved past the pin by the next pass, so none is watched now and no
/// session is told of a switch that would not come in its minute.
pub fn watches(plan: &Plan, input: &Input, ended: &Ended, now: i64, cap: usize, deadlines: &mut Deadlines, log: &mut Vec<(&'static str, String)>) -> Vec<Watch> {
    let wait_s = i64::from(input.limits.notice_wait_min) * 60;
    // a moment that falls on a whole second reads the same second
    // whatever float noise the clock's move left in `h`: a held deadline
    // is the least read over the passes and must not depend on how many
    // passes read it
    let at = |h: f64| now + (h * 3600.0 + AT_NOISE_S) as i64;
    let pinned = |sid: u64| ended.cancelled.iter().any(|c| c.0 == sid) || ended.missed.contains(&sid);
    let v = plan
        .switches
        .iter()
        .filter(|s| s.order == 0 && !pinned(s.sid))
        .filter_map(|s| {
            let p = input.panes.iter().find(|p| p.sid == s.sid && p.on == s.from)?;
            let w = Watched { open_at: at(s.t_open), dead_at: at(s.t_dead), exempt: s.exempt, clean_per_h: p.clean_per_h, long_background: p.long_background, lost_work: p.lost_work, gain: s.gain, noticed_at: None };
            let (w, stale) = deadlines.hold(s.sid, s.from, s.to, w, now, wait_s);
            if let Some(held) = stale {
                log.push(("sched.exec", format!("sid={} from={} to={} deadline_restarted held_ago_s={} dead_in_s={}", s.sid, s.from, s.to, now - held, w.dead_at - now)));
            }
            Some(Watch { sid: s.sid, from: s.from, to: s.to, w })
        })
        .take(cap)
        .collect();
    deadlines.passed();
    v
}

/// A digest of what the plan read, in tenths of a point and minutes.
pub fn digest(input: &Input) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let q = |x: f64| (x * 1e3).round() as i64;
    for a in input.accounts {
        (a.q.id, q(a.q.r), q(a.q.f), (a.q.t * 60.0) as i64, a.q.open, q(a.spare)).hash(&mut h);
    }
    for p in input.panes {
        (p.sid, p.on, q(p.speed[0] * 100.0), q(p.speed[1] * 100.0)).hash(&mut h);
    }
    (q(input.young[0] * 100.0), q(input.young[1] * 100.0), q(input.pi)).hash(&mut h);
    h.finish()
}

/// A closed calibration window for the log: the ratio, the factor in
/// force, and each counted account's loss / ask in points.
pub fn calib_line(c: &Closed, factor: f64) -> String {
    let ratio = c.ratio.map_or("-".to_string(), |r| format!("{r:.3}"));
    let mut s = format!("ratio={ratio} factor={factor:.3} used={:.1} want={:.1}", 100.0 * c.used, 100.0 * c.want);
    for (id, used, want) in &c.accounts {
        s.push_str(&format!(" P{id}={:.1}/{:.1}", 100.0 * used, 100.0 * want));
    }
    s
}
