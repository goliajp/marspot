//! Whether an account's login still works, judged from what its usage
//! endpoint answers.
//!
//! One refused request does not say the login is gone: the CLI renews
//! its token every few hours, and a request sent with the old one in
//! that moment is refused.  A refusal only puts the login in doubt; the
//! stored login is read again and the endpoint asked once more
//! [`LOOK_AGAIN_S`] later, and a second refusal of the login that is
//! still the stored one is what says it is gone.  There is no third
//! look: after that the reader's own interval goes on.  A refused login
//! that is then not stored any more is gone as well, once two looks in a
//! row found none: a keychain that did not answer reads the same.

/// How long after a refusal the login is read and tried again.  A
/// renewal takes the CLI a few seconds.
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
    /// Refused once, at this unix time, and not settled since.  The
    /// account counts as before.  `missed`: the last look found no login
    /// stored.
    Doubted { since: i64, missed: bool },
    /// A person has to log in again.  It stays so until a read succeeds.
    LoggedOut,
}

/// What one request said about the login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Taken,
    /// `current`: the login refused is still the one stored.
    Refused { current: bool },
    /// No login is stored, or the keychain did not answer.
    Missing,
    /// A login is stored and nothing is known of it: no answer, told to
    /// wait, or it has run out.
    Silent,
}

impl Auth {
    /// What is known after `look` at unix time `at`.  Every reader's
    /// "logged out" is decided here and nowhere else.
    pub fn after(self, look: Look, at: i64) -> Auth {
        match (self, look) {
            (_, Look::Taken) => Auth::Ok,
            (Auth::Doubted { missed: true, .. }, Look::Missing) => Auth::LoggedOut,
            (Auth::Doubted { since, .. }, Look::Missing) => Auth::Doubted { since, missed: true },
            (Auth::Doubted { since, .. }, Look::Silent) => Auth::Doubted { since, missed: false },
            (known, Look::Missing | Look::Silent) => known,
            (Auth::LoggedOut, Look::Refused { .. }) => Auth::LoggedOut,
            // one dated ahead is from before the clock was set back
            (Auth::Doubted { since, .. }, Look::Refused { current }) if (0..=DOUBT_STANDS_S).contains(&(at - since)) => {
                if current && at - since >= LOOK_AGAIN_S { Auth::LoggedOut } else { Auth::Doubted { since, missed: false } }
            }
            (Auth::Ok | Auth::Doubted { .. }, Look::Refused { .. }) => Auth::Doubted { since: at, missed: false },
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

    const fn doubt(since: i64) -> Auth {
        Auth::Doubted { since, missed: false }
    }

    #[test]
    fn each_look_moves_the_login_as_listed() {
        let doubted = doubt(T);
        let missed = Auth::Doubted { since: T, missed: true };
        let second = T + LOOK_AGAIN_S;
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
            (doubted, CURRENT, T - 3_600, doubt(T - 3_600), "a doubt dated ahead is not one either"),
            (Auth::Ok, Look::Missing, T, Auth::Ok, "no login where none was refused"),
            (doubted, Look::Missing, second, missed, "one miss may be the keychain"),
            (missed, Look::Missing, T + 300, Auth::LoggedOut, "gone"),
            (missed, Look::Missing, late, Auth::LoggedOut, "gone, however long the next look took"),
            (missed, Look::Silent, T + 300, doubted, "it is stored after all"),
            (missed, REPLACED, T + 300, doubted, "stored and renewed"),
            (missed, CURRENT, T + 300, Auth::LoggedOut, "stored and refused again"),
            (missed, Look::Taken, T + 300, Auth::Ok, "someone logged in"),
            (Auth::LoggedOut, Look::Missing, T, Auth::LoggedOut, "still"),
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
    fn only_a_doubt_of_this_pass_is_looked_at_again() {
        let doubted = doubt(T);
        assert_eq!(doubted.look_again_at(T), Some(T + LOOK_AGAIN_S));
        assert_eq!(doubted.look_again_at(T + 300), None, "its second look is over");
        assert_eq!((Auth::Ok.look_again_at(0), Auth::LoggedOut.look_again_at(0)), (None, None));
    }
}
