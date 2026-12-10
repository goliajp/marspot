//! The calibration as text, so that a process started again goes on
//! from the factor in force and the window open when the last one
//! stopped.  The shell starts again often (every self-update), far more
//! often than a window lasts, and a calibration that starts empty each
//! time would seldom close a window at all.
//!
//! One record per line, words separated by spaces, `key=value` after
//! the first word.  The first line is `calib v<n>`; a key keeps its
//! meaning in every version, so a reader takes any version and reads
//! the keys and lines it knows, skipping the rest.  A known key that
//! does not parse drops the whole text: the process then starts empty,
//! as it did before the text existed.

use super::{Calib, RANGE, Window};

const VERSION: u32 = 1;
/// Account lines read at most: every account id fits.
const ACCOUNTS_CAP: usize = 256;

impl Calib {
    /// The state a later process restores with `from_text`.
    pub fn text(&self) -> String {
        let w = &self.win;
        let mut s = format!("calib v{VERSION}\nstate factor={} ratio={} last={}\n", self.factor, opt(self.ratio), self.last);
        if w.live {
            s.push_str(&format!("window at={}\n", w.at));
            for j in 0..w.ids.len() {
                s.push_str(&format!("account id={} r={} t={} asked={} skip={}\n", w.ids[j], w.r[j], w.t[j], w.asked[j], u8::from(w.skip[j])));
            }
        }
        s
    }

    /// The state `text` wrote; `None` when it is not a calibration's.
    pub fn from_text(text: &str) -> Option<Calib> {
        let mut lines = text.lines();
        let head = lines.next()?;
        head.strip_prefix("calib v")?.parse::<u32>().ok()?;
        let mut c = Calib::default();
        let mut window = None;
        let mut win = Window::default();
        for line in lines {
            let mut words = line.split(' ');
            let kind = words.next().unwrap_or("");
            let kv = || line.split(' ').skip(1).filter_map(|w| w.split_once('='));
            match kind {
                "state" => {
                    for (k, v) in kv() {
                        match k {
                            "factor" => c.factor = v.parse().ok().filter(|f: &f64| (RANGE[0]..=RANGE[1]).contains(f))?,
                            "ratio" => c.ratio = if v == "-" { None } else { Some(v.parse().ok()?) },
                            "last" => c.last = v.parse().ok()?,
                            _ => {}
                        }
                    }
                }
                "window" => {
                    for (k, v) in kv() {
                        if k == "at" {
                            window = Some(v.parse::<i64>().ok()?);
                        }
                    }
                }
                "account" if win.ids.len() < ACCOUNTS_CAP => {
                    let (mut id, mut r, mut t, mut asked, mut skip) = (None, None, None, None, None);
                    for (k, v) in kv() {
                        match k {
                            "id" => id = Some(v.parse::<u8>().ok()?),
                            "r" => r = Some(v.parse::<f64>().ok()?),
                            "t" => t = Some(v.parse::<f64>().ok()?),
                            "asked" => asked = Some(v.parse::<f64>().ok()?),
                            "skip" => skip = Some(v.parse::<u8>().ok()? != 0),
                            _ => {}
                        }
                    }
                    win.ids.push(id?);
                    win.r.push(r?);
                    win.t.push(t?);
                    win.asked.push(asked?);
                    win.skip.push(skip?);
                }
                _ => {}
            }
        }
        if let Some(at) = window {
            win.live = true;
            win.at = at;
            c.win = win;
        }
        Some(c)
    }
}

fn opt(x: Option<f64>) -> String {
    x.map_or("-".into(), |v| v.to_string())
}
