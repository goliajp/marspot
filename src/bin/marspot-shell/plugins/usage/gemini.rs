//! Gemini accounts in the feeds: one row per gemini home.  gemini has
//! no usage endpoint marspot reads, so the one reading of an account is
//! a refusal the gemini plugin saw (a quota error or fallback in a
//! session file, the quota dialog on a pane's screen), whatever
//! `gemini.allocation` is set to.
//!
//! A refusal is a model window of a day, used up, read when gemini
//! refused (`as_of`), resetting when gemini said it does; when it did
//! not say, the reset is null.  It stays in the feed until its reset
//! passes, a day after it when the reset is not known (no gemini quota
//! window is longer), a newer refusal of the same models replaces it,
//! or the account answers on a model it covers after it.  A row with
//! no refusal standing says nothing was collected (`unknown`).

use std::path::Path;
use std::sync::Mutex;

use super::feed::{Account, ModelWindow, Window};
use super::login_read;
use crate::plugins::gemini::{config_dir, profile_dirs_in, Scope};

const DAY_S: i64 = 86_400;
const DAY_MINUTES: i64 = 1_440;

/// Refusals and answers kept between passes; far more than accounts
/// times models.
const HEARD_CAP: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::plugins) struct Refused {
    pub profile: u8,
    pub scope: Scope,
    pub at: i64,
    /// When gemini said it resets; `None` when it did not say.
    pub resets: Option<i64>,
}

/// What the gemini plugin saw of its accounts: the latest refusal per
/// account and models, and when each account last answered on each
/// model.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::plugins) struct Heard {
    pub refusals: Vec<Refused>,
    pub answers: Vec<(u8, String, i64)>,
}

static HEARD: Mutex<Heard> = Mutex::new(Heard { refusals: Vec::new(), answers: Vec::new() });

fn heard_lock() -> std::sync::MutexGuard<'static, Heard> {
    HEARD.lock().unwrap_or_else(|p| p.into_inner())
}

impl Heard {
    fn refusal(&mut self, r: Refused) {
        let same = |h: &Refused| h.profile == r.profile && h.scope == r.scope;
        match self.refusals.iter_mut().find(|h| same(h)) {
            Some(h) if h.at >= r.at => {}
            Some(h) => *h = r,
            None => {
                if self.refusals.len() >= HEARD_CAP {
                    if let Some(i) = self.refusals.iter().enumerate().min_by_key(|(_, h)| h.at).map(|(i, _)| i) {
                        self.refusals.swap_remove(i);
                    }
                }
                self.refusals.push(r);
            }
        }
    }

    fn answer(&mut self, profile: u8, model: &str, at: i64) {
        match self.answers.iter_mut().find(|(p, m, _)| *p == profile && m == model) {
            Some(a) => a.2 = a.2.max(at),
            None => {
                if self.answers.len() >= HEARD_CAP {
                    if let Some(i) = self.answers.iter().enumerate().min_by_key(|(_, a)| a.2).map(|(i, _)| i) {
                        self.answers.swap_remove(i);
                    }
                }
                self.answers.push((profile, model.to_string(), at));
            }
        }
    }
}

/// Account `profile` refused the models of `scope` at `at`.
pub(in crate::plugins) fn heard_refusal(profile: u8, scope: Scope, at: i64, resets: Option<i64>) {
    heard_lock().refusal(Refused { profile, scope, at, resets });
}

/// Account `profile` answered on `model` at `at`.
pub(in crate::plugins) fn heard_answer(profile: u8, model: &str, at: i64) {
    heard_lock().answer(profile, model, at);
}

pub(in crate::plugins) fn heard() -> Heard {
    heard_lock().clone()
}

/// As after a restart: nothing heard yet.
#[cfg(test)]
pub(super) fn forget() {
    *heard_lock() = Heard::default();
}

/// The refusals standing at `now` in the feed `body` this module
/// wrote, as the shell found it when it started: a refusal seen before
/// a restart keeps its time when it is seen again.
pub(in crate::plugins) fn standing_in(body: &str, now: i64) -> Vec<Refused> {
    let mut out = Vec::new();
    for a in super::feed_load::load(body) {
        let Some(profile) = super::samples::profile_of(&a.name) else { continue };
        for m in a.models.iter().filter(|m| !over(&m.window, now)) {
            out.push(Refused { profile, scope: Scope::of_label(&m.label), at: m.window.seen.min(now), resets: m.window.reset });
        }
    }
    out
}

fn over(w: &Window, now: i64) -> bool {
    ended(w.seen, w.reset, now)
}

/// A refusal read at `seen` no longer stands at `now`: its reset has
/// passed, or a day after it when gemini gave none.
fn ended(seen: i64, reset: Option<i64>, now: i64) -> bool {
    reset.map_or(seen + DAY_S <= now, |r| r <= now)
}

impl Refused {
    /// It still stands at `now`, as the feed keeps it.
    pub(in crate::plugins) fn stands(&self, now: i64) -> bool {
        !ended(self.at, self.resets, now)
    }
}

/// One account per numbered profile; the default home only when there
/// is none and gemini has made its directory there.  Each carries what
/// its login file says of the login.
pub(super) fn accounts(home: &Path, now: i64) -> Vec<Account> {
    let numbered = profile_dirs_in(home);
    let account = |name: String, root: &Path| Account { name, login: login_read::gemini(&config_dir(root), now), ..Account::default() };
    if numbered.is_empty() {
        return config_dir(home).is_dir().then(|| account("Gemini".into(), home)).into_iter().collect();
    }
    numbered.into_iter().map(|(n, root)| account(format!("Gemini {n}"), &root)).collect()
}

/// `fresh`, one row per home, each with the refusals of its account
/// that stand at `now`: those `held` from the last feed and those in
/// `heard`.
pub(super) fn with_refusals(mut fresh: Vec<Account>, held: &[Account], heard: &Heard, now: i64) -> Vec<Account> {
    for a in &mut fresh {
        let Some(profile) = super::samples::profile_of(&a.name) else { continue };
        let mut models: Vec<ModelWindow> = held.iter().find(|h| h.name == a.name).map(|h| h.models.clone()).unwrap_or_default();
        // a refusal read back from a clock that has since been set back would
        // outlast every later refusal and reply until a day after it
        for m in &mut models {
            m.window.seen = m.window.seen.min(now);
        }
        for r in heard.refusals.iter().filter(|r| r.profile == profile) {
            let label = r.scope.label();
            let window = ModelWindow { label: label.clone(), minutes: Some(DAY_MINUTES), window: Window::new(1.0, r.resets, r.at) };
            match models.iter_mut().find(|m| m.label == label) {
                Some(m) if m.window.seen >= r.at => {}
                Some(m) => *m = window,
                None => models.push(window),
            }
        }
        let answered = |m: &ModelWindow| {
            let scope = Scope::of_label(&m.label);
            heard.answers.iter().any(|(p, model, at)| *p == profile && *at > m.window.seen && scope.covers(Some(model)))
        };
        models.retain(|m| !over(&m.window, now) && !answered(m));
        marspot_sort::by_key(&mut models, |m| m.label.clone());
        a.last_read = models.iter().map(|m| m.window.seen).max().unwrap_or(0);
        a.models = models;
    }
    fresh
}

/// The feed a pass writes when these refusals were heard: a row per
/// account they name.
#[cfg(test)]
pub(in crate::plugins) fn feed_with(refusals: Vec<Refused>, now: i64) -> String {
    let mut profiles: Vec<u8> = refusals.iter().map(|r| r.profile).collect();
    profiles.sort_unstable();
    profiles.dedup();
    let fresh = profiles.iter().map(|p| Account { name: format!("Gemini {p}"), ..Account::default() }).collect();
    let rows = with_refusals(fresh, &[], &Heard { refusals, answers: Vec::new() }, now);
    super::feed::render_rows(rows.iter(), now)
}

#[cfg(test)]
#[path = "gemini_tests.rs"]
mod tests;
