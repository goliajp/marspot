//! What the guard knows that the next image needs: the flags the
//! terminal had while the shell was last in front, and what is owed.
//!
//! A full-screen program can run for hours, through any number of
//! updates. An image that starts while it runs has never seen the shell
//! in front, so without these it could not tell what a failed or killed
//! program took away: zsh copies the raw settings, the next command is
//! handed them, and one that saves and puts back what it was handed
//! prints its farewell with bare line feeds.

use std::collections::HashMap;

use super::LineGuard;
use super::flags::Flags;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Carried {
    kept: Option<Flags>,
    owed: Option<Flags>,
}

impl LineGuard {
    pub fn carried(&self) -> Carried {
        Carried { kept: self.kept, owed: self.owed }
    }

    /// Takes up where the last image left off, and looks at once: the
    /// job in front is watched anew, and an idle full-screen program
    /// may print nothing before it is ended. Its exit reaches this
    /// image's queue only if it was still running at that look.
    pub fn adopt(&mut self, c: Carried) {
        self.kept = c.kept;
        self.owed = c.owed;
        self.look_owed = true;
    }

    #[cfg(test)]
    pub fn repairs(&self) -> u64 {
        self.repairs
    }

    #[cfg(test)]
    pub fn pending(&self) -> bool {
        self.owed.is_some()
    }

    #[cfg(test)]
    pub fn job_seen(&self) -> Option<libc::pid_t> {
        self.job.as_ref().map(|j| j.leader)
    }

    /// A look was put off and is still owed.
    #[cfg(test)]
    pub fn look_owed(&self) -> bool {
        self.look_owed
    }

    #[cfg(test)]
    pub fn stall_enter_until(&mut self, until: Option<Box<dyn FnMut() -> bool + Send>>) {
        self.enter_stalls = until;
    }

    /// Lifting it makes up the looks put off meanwhile.
    #[cfg(test)]
    pub fn set_blind(&mut self, on: bool) {
        self.blind = on;
        self.look_owed |= !on;
    }
}

#[cfg(test)]
impl Carried {
    pub fn kept_output(&self) -> Option<libc::tcflag_t> {
        self.kept.map(|k| k.output)
    }
}

impl Carried {
    /// Manifest lines; none for what is not known.
    pub fn write(&self, body: &mut String) {
        for (key, flags) in [("tty_kept", self.kept), ("tty_owed", self.owed)] {
            if let Some(f) = flags {
                body.push_str(&format!("{key}={}:{}:{}\n", f.input, f.output, f.local));
            }
        }
    }

    /// From a manifest; an image before these fields knew nothing to carry.
    pub fn read(fields: &HashMap<String, String>) -> Carried {
        let flags = |key: &str| {
            let mut it = fields.get(key)?.split(':').map(|n| n.parse::<libc::tcflag_t>().ok());
            let f = Flags { input: it.next()??, output: it.next()??, local: it.next()?? };
            it.next().is_none().then_some(f)
        };
        Carried { kept: flags("tty_kept"), owed: flags("tty_owed") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(body: &str) -> HashMap<String, String> {
        body.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn what_is_written_reads_back() {
        let kept = Flags { input: libc::ICRNL, output: libc::OPOST | libc::ONLCR, local: libc::ISIG };
        let c = Carried { kept: Some(kept), owed: Some(super::super::flags::OUTPUT) };
        let mut body = String::new();
        c.write(&mut body);
        assert_eq!(Carried::read(&fields(&body)), c);
        let none = Carried::default();
        let mut body = String::new();
        none.write(&mut body);
        assert!(body.is_empty());
        assert_eq!(Carried::read(&fields(&body)), none);
    }

    #[test]
    fn a_malformed_field_is_not_known() {
        let f = fields("tty_kept=1:2\ntty_owed=1:2:3:4\n");
        assert_eq!(Carried::read(&f), Carried::default());
    }
}
