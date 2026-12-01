//! Logins that need a person, as the rest of the shell sees them: the
//! tone each account's profile badge is drawn in, and one notice each
//! time an account's login becomes more urgent.  Which accounts were
//! told what is kept beside the feeds, so a restart does not tell them
//! again.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

use marspot::cc_usage::login::{judge, known_fine, sentence, LoginAgent, LoginFacts};
use marspot_peer::json::{self, Value};
use marspot_term::{lx_info, lx_warn};

use super::feed::{Account, ReadState};
use super::samples::profile_of;

/// Notices not yet shown; the oldest goes first when there are more.
const NOTICES_CAP: usize = 16;

/// `(agent, profile, tone)` of every account whose login needs a person.
static TONES: Mutex<Vec<(LoginAgent, u8, u8)>> = Mutex::new(Vec::new());
static NOTICES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// `text` as the badge of a pane the plugin `plugin` drives: toned
/// when it names a profile (`P6@…`, `P6 …`) whose login needs a person.
pub(in crate::plugins) fn badge(plugin: &str, text: &str) -> String {
    let tone = LoginAgent::of_plugin(plugin).zip(badge_profile(text)).and_then(|(agent, n)| {
        let tones = TONES.lock().unwrap_or_else(|p| p.into_inner());
        tones.iter().find(|(a, p, _)| *a == agent && *p == n).map(|t| t.2)
    });
    marspot::shell_proto::toned_badge(tone.unwrap_or(0), text)
}

/// The profile a badge leads with.
fn badge_profile(text: &str) -> Option<u8> {
    let rest = text.strip_prefix('P')?;
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let after = rest[end..].chars().next();
    matches!(after, None | Some(' ' | '@')).then(|| rest[..end].parse().ok()).flatten()
}

/// What the shell is to show over the focused pane, oldest first.
pub(crate) fn take_notices() -> Vec<String> {
    NOTICES.lock().unwrap_or_else(|p| p.into_inner()).drain(..).collect()
}

pub(super) fn facts(a: &Account) -> LoginFacts {
    LoginFacts {
        expires_at: a.login.expires_at,
        last_refresh: a.login.last_refresh,
        logged_in: a.login.logged_in,
        refused: a.read == ReadState::AuthFailed,
    }
}

/// The tone each account was last told in, by account name.
pub(super) struct Told {
    path: PathBuf,
    told: BTreeMap<String, u8>,
}

impl Told {
    pub(super) fn load(path: PathBuf) -> Told {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let told = json::parse(&text).ok().and_then(|v| match v {
            Value::Obj(pairs) => {
                let mut told = BTreeMap::new();
                told.extend(pairs.into_iter().filter_map(|(k, v)| Some((k, u8::try_from(v.i64()?).ok()?))));
                Some(told)
            }
            _ => None,
        });
        Told { path, told: told.unwrap_or_default() }
    }

    /// After a pass over `accounts`: every account's tone for the
    /// badges, and a notice for each that is more urgent than it was
    /// last told.  One known to need nobody any more is forgotten, so it
    /// is told again should it come back; one that cannot be read this
    /// pass keeps what it was told.
    pub(super) fn pass(&mut self, accounts: &[&[Account]], now: i64) {
        let before = self.told.clone();
        let mut tones = Vec::new();
        let mut seen = BTreeMap::new();
        for a in accounts.iter().flat_map(|list| list.iter()) {
            let Some(agent) = LoginAgent::of_name(&a.name) else { continue };
            let f = facts(a);
            let Some((tone, says)) = judge(agent, &f, now) else {
                if let Some(t) = self.told.get(&a.name).filter(|_| !known_fine(agent, &f, now)) {
                    seen.insert(a.name.clone(), *t);
                }
                continue;
            };
            let tone = tone as u8;
            if let Some(n) = profile_of(&a.name) {
                tones.push((agent, n, tone));
            }
            if self.told.get(&a.name).is_none_or(|t| *t < tone) {
                tell(sentence(&a.name, says));
                lx_info!("usage.login.told", "login needs a person", account = a.name.clone(), tone = tone);
            }
            seen.insert(a.name.clone(), tone);
        }
        self.told = seen;
        *TONES.lock().unwrap_or_else(|p| p.into_inner()) = tones;
        if self.told != before {
            self.save();
        }
    }

    fn save(&self) {
        let body = Value::Obj(self.told.iter().map(|(k, v)| (k.clone(), Value::from(i64::from(*v)))).collect()).to_json();
        if let Err(e) = super::feed::write_atomic(&self.path, &body) {
            lx_warn!("usage.login.told_write_failed", &e.to_string());
        }
    }
}

fn tell(text: String) {
    {
        let mut notices = NOTICES.lock().unwrap_or_else(|p| p.into_inner());
        if notices.len() == NOTICES_CAP {
            notices.pop_front();
        }
        notices.push_back(text);
    }
    crate::pump::knock();
}

#[cfg(test)]
#[path = "login_tone_tests.rs"]
mod tests;
