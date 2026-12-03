//! Whether an account's login still works, judged from what its usage
//! endpoint answers.
//!
//! One refused request does not say the login is gone: the CLI renews
//! its token every few hours, and a request sent with the old one in
//! that moment is refused.  A refusal only puts the login in doubt; the
//! stored login is read again and the endpoint asked once more
//! [`LOOK_AGAIN_S`] later, and a second refusal of the login that is
//! still the stored one is what says it is gone.  There is no third
//! look: after that the reader's own interval goes on.
//!
//! A login that is not stored any more is gone as well, refused before
//! or not, once two looks in a row, [`LOOK_AGAIN_S`] or more apart,
//! found none.  A keychain that did not answer, is locked or failed is
//! not one without the login: such a look says nothing.  Nor does one
//! that finds none for an account no login was ever found for: it may
//! use an API key or a token from the environment, or keep its login
//! under a name this does not look for.

/// How long after a refusal the login is read and tried again, and how
/// far apart two looks that find none stored have to be.  A renewal
/// takes the CLI a few seconds.
pub const LOOK_AGAIN_S: i64 = 20;

/// A doubt older than this is about an earlier renewal: the next refusal
/// starts a new one.  A doubt is this old only when nothing since
/// answered either way.
pub const DOUBT_STANDS_S: i64 = 15 * 60;

/// What is known of an account's login.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Auth {
    #[default]
    Ok,
    /// Not refused, and first found stored no more at this unix time, by
    /// the last look.  The account counts as before.
    Missed { at: i64 },
    /// Refused once, at this unix time, and not settled since.  The
    /// account counts as before.  `missed`: when it was then first found
    /// stored no more, by the last look.
    Doubted { since: i64, missed: Option<i64> },
    /// A person has to log in again.  It stays so until a read succeeds.
    LoggedOut,
}

/// What one request said about the login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Taken,
    /// `current`: the login refused is still the one stored.
    Refused { current: bool },
    /// No login is stored.  `seen`: one was found for the account
    /// before, at any time.
    Missing { seen: bool },
    /// Nothing is known of it: what is stored could not be read or has
    /// run out, or the endpoint gave no answer or said to wait.
    Silent,
}

impl Auth {
    /// What is known after `look` at unix time `at`.  Every reader's
    /// "logged out" is decided here and nowhere else.
    pub fn after(self, look: Look, at: i64) -> Auth {
        let twice = |first: i64| at - first >= LOOK_AGAIN_S;
        match (self.dated_by(at), look) {
            (_, Look::Taken) => Auth::Ok,
            (Auth::LoggedOut, _) => Auth::LoggedOut,
            (Auth::Ok | Auth::Missed { .. }, Look::Silent) | (Auth::Ok, Look::Missing { seen: false }) => Auth::Ok,
            (Auth::Doubted { since, .. }, Look::Silent) => Auth::Doubted { since, missed: None },
            (Auth::Missed { at: first } | Auth::Doubted { missed: Some(first), .. }, Look::Missing { .. }) if twice(first) => Auth::LoggedOut,
            (Auth::Ok, Look::Missing { seen: true }) => Auth::Missed { at },
            (Auth::Doubted { since, missed: None }, Look::Missing { .. }) => Auth::Doubted { since, missed: Some(at) },
            (known, Look::Missing { .. }) => known,
            (Auth::Doubted { since, .. }, Look::Refused { current }) if at - since <= DOUBT_STANDS_S => {
                if current && twice(since) { Auth::LoggedOut } else { Auth::Doubted { since, missed: None } }
            }
            (_, Look::Refused { .. }) => Auth::Doubted { since: at, missed: None },
        }
    }

    /// Itself, with no time in it after `at`.  One that is comes from
    /// before the clock was set back, and left as it is would be a doubt
    /// of every pass until the clock is there again.
    fn dated_by(self, at: i64) -> Auth {
        match self {
            Auth::Missed { at: first } => Auth::Missed { at: first.min(at) },
            Auth::Doubted { since, missed } => Auth::Doubted { since: since.min(at), missed: missed.map(|m| m.min(at)) },
            Auth::Ok | Auth::LoggedOut => self,
        }
    }

    /// When to look again, for a login that came in doubt at `from` or
    /// later.  An older doubt has had its second look.
    pub fn look_again_at(self, from: i64) -> Option<i64> {
        match self {
            Auth::Doubted { since, .. } if since >= from => Some(since + LOOK_AGAIN_S),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_794_290_114;
    const CURRENT: Look = Look::Refused { current: true };
    const REPLACED: Look = Look::Refused { current: false };
    const MISSING: Look = Look::Missing { seen: true };

    const fn doubt(since: i64) -> Auth {
        Auth::Doubted { since, missed: None }
    }

    #[test]
    fn each_look_moves_the_login_as_listed() {
        let doubted = doubt(T);
        let second = T + LOOK_AGAIN_S;
        let missed = Auth::Doubted { since: T, missed: Some(second) };
        let late = T + DOUBT_STANDS_S + 1;
        for (from, look, at, want, why) in [
            (Auth::Ok, Look::Silent, T, Auth::Ok, "no answer says nothing"),
            (Auth::Ok, CURRENT, T, doubted, "one refusal is a doubt"),
            (Auth::Ok, REPLACED, T, doubted, "also of a token since replaced"),
            (doubted, CURRENT, second - 1, doubted, "too soon to be a second look"),
            (doubted, CURRENT, second, Auth::LoggedOut, "refused again with the login stored"),
            (doubted, REPLACED, second, doubted, "renewed while it was asked"),
            (doubted, Look::Silent, second, doubted, "the second look said nothing"),
            (doubted, CURRENT, T + 300, Auth::LoggedOut, "the next reading settles it then"),
            (doubted, CURRENT, late, doubt(late), "an old doubt is not a first refusal"),
            (doubted, MISSING, second, missed, "one miss closes nothing"),
            (missed, MISSING, second + 1, missed, "nor does one right after it"),
            (missed, MISSING, T + 300, Auth::LoggedOut, "gone"),
            (missed, MISSING, late, Auth::LoggedOut, "gone, however long the next look took"),
            (missed, Look::Silent, T + 300, doubted, "not two in a row"),
            (missed, REPLACED, T + 300, doubted, "stored and renewed"),
            (missed, CURRENT, T + 300, Auth::LoggedOut, "stored and refused again"),
            (missed, Look::Taken, T + 300, Auth::Ok, "someone logged in"),
            (Auth::LoggedOut, MISSING, T, Auth::LoggedOut, "still"),
            (doubted, Look::Taken, second, Auth::Ok, "it answered"),
            (Auth::LoggedOut, CURRENT, T, Auth::LoggedOut, "still"),
            (Auth::LoggedOut, REPLACED, T, Auth::LoggedOut, "a new token has to be taken first"),
            (Auth::LoggedOut, Look::Silent, T, Auth::LoggedOut, "still"),
            (Auth::LoggedOut, Look::Taken, T, Auth::Ok, "someone logged in"),
        ] {
            assert_eq!(from.after(look, at), want, "{why}");
        }
    }

    #[test]
    fn a_login_never_refused_is_gone_at_the_second_miss_in_a_row() {
        let missed = Auth::Missed { at: T };
        let second = T + LOOK_AGAIN_S;
        for (from, look, at, want, why) in [
            (Auth::Ok, MISSING, T, missed, "one miss closes nothing"),
            (missed, MISSING, T + 1, missed, "nor does one right after it"),
            (missed, MISSING, second, Auth::LoggedOut, "gone"),
            (missed, Look::Silent, second, Auth::Ok, "not two in a row"),
            (missed, Look::Taken, second, Auth::Ok, "stored again"),
            (missed, CURRENT, second, doubt(second), "stored again, and refused once"),
        ] {
            assert_eq!(from.after(look, at), want, "{why}");
        }
    }

    #[test]
    fn an_account_no_login_was_found_for_is_not_logged_out() {
        let none = Look::Missing { seen: false };
        assert_eq!(Auth::Ok.after(none, T).after(none, T + 300).after(none, T + 600), Auth::Ok);
        assert_eq!(Auth::LoggedOut.after(none, T), Auth::LoggedOut, "still, until one is taken");
    }

    #[test]
    fn a_time_ahead_of_the_clock_is_the_next_looks_own() {
        let (ahead, missed) = (doubt(T + 3_600), Auth::Missed { at: T + 3_600 });
        for look in [CURRENT, REPLACED, Look::Silent] {
            assert_eq!(ahead.after(look, T), doubt(T), "{look:?}");
        }
        assert_eq!(ahead.after(MISSING, T), Auth::Doubted { since: T, missed: Some(T) });
        assert_eq!(missed.after(MISSING, T), Auth::Missed { at: T });
        assert_eq!(ahead.after(Look::Silent, T).look_again_at(T + 300), None, "no doubt of the next pass");
    }

    #[test]
    fn only_a_doubt_of_this_pass_is_looked_at_again() {
        let doubted = doubt(T);
        assert_eq!(doubted.look_again_at(T), Some(T + LOOK_AGAIN_S));
        assert_eq!(doubted.look_again_at(T + 300), None, "its second look is over");
        assert_eq!((Auth::Ok.look_again_at(0), Auth::LoggedOut.look_again_at(0)), (None, None));
    }
}
