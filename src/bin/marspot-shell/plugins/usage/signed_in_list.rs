//! `marspot-shell --signed-in`: the accounts someone is logged in to, by
//! the rule marspot itself offers and picks accounts by, for a script
//! that writes a login and wants to know it took.
//!
//! Output, one line per account, fields separated by one tab:
//!
//! ```text
//! <agent>\t<number>\t<who>\t<dir>
//! ```
//!
//! - `agent`: `claude`, `codex`, `gemini` or `kimi`, in that order
//! - `number`: the profile number, ascending; 0 is gemini's or kimi's
//!   default home, listed only when it has no numbered profile
//! - `who`: the address or id the login names, `-` when it names none;
//!   a control character in it is written as `?`
//! - `dir`: the account's directory under `$HOME`, as listed there (not
//!   resolved through links); last, so it may hold a tab
//!
//! Nothing else is printed and the exit status is 0, also when nobody is
//! logged in anywhere.  Reads the agents' files under `$HOME` and, for
//! each claude profile with an address, the keychain entry its login is
//! kept in, given at most two seconds per profile to answer; nothing
//! else: no network, no state directory, no lock, nothing written.  A
//! token in a login file or the keychain is looked at only to see that
//! it is there; none is printed.

use std::path::Path;

use super::login_read::signed_in::who;
use crate::plugins::handoff::{self, Agent};

const AGENTS: [Agent; 4] = [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Kimi];

/// The lines for the user whose home is `home`.
pub(crate) fn lines(home: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for a in AGENTS {
        for (n, dir) in handoff::profiles_in(a, home) {
            let Some(id) = who(a, &dir) else { continue };
            let id: String = if id.is_empty() { "-".into() } else { id.chars().map(|c| if c.is_control() { '?' } else { c }).collect() };
            out.push(format!("{}\t{n}\t{id}\t{}", a.key(), dir.display()));
        }
    }
    out
}

/// The flag's whole run: print [`lines`] for `$HOME`.
pub(crate) fn main() -> i32 {
    // a reader that stops early (`grep -q`) ends this quietly, as in the other listings
    // SAFETY: one thread, before anything is written
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let Some(home) = std::env::var_os("HOME") else { return 0 };
    for l in lines(Path::new(&home)) {
        println!("{l}");
    }
    0
}

#[cfg(test)]
#[path = "signed_in_list_tests.rs"]
mod tests;
