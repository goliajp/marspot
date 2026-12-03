//! Which directories in the user's home are an agent's: the default one
//! and the numbered one of each further account, `~/.claude-profile-2`.
//!
//! The whole name counts.  An agent keeps things of its own beside its
//! directories under names that begin the same way (`~/.claude-profile-2.lock`
//! is the directory Claude Code holds while it renews a login), and
//! nothing of ours belongs in those.

use std::path::{Path, PathBuf};

use super::AgentKind;

impl AgentKind {
    /// The name of the agent's default directory in the user's home.
    pub fn home_name(self) -> &'static str {
        match self {
            AgentKind::Claude => ".claude",
            AgentKind::Codex => ".codex",
            AgentKind::Gemini => ".gemini",
            AgentKind::Kimi => ".kimi-code",
        }
    }

    /// The account number `name` is the directory name of: 1 to 255,
    /// written without leading zeros.  0 stands for the default
    /// directory everywhere, so no directory is numbered that.
    pub fn profile_number(self, name: &str) -> Option<u8> {
        let digits = name.strip_prefix(self.home_name())?.strip_prefix("-profile-")?;
        // `parse` also takes a sign
        let plain = !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse().ok().filter(|_| plain)
    }

    /// The account number of a directory, by the last part of its path.
    pub fn profile_of(self, dir: &Path) -> Option<u8> {
        self.profile_number(dir.file_name()?.to_str()?)
    }

    /// Every numbered account directory under `home`, by number; a link
    /// to a directory is one.
    pub fn profile_dirs(self, home: &Path) -> Vec<(u8, PathBuf)> {
        let mut out: Vec<(u8, PathBuf)> = std::fs::read_dir(home)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((self.profile_number(e.file_name().to_str()?)?, e.path())))
            .filter(|(_, p)| p.is_dir())
            .collect();
        marspot_sort::by_key(&mut out, |(n, _)| *n);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_homes_only_a_whole_numbered_name_is_an_account() {
        for k in AgentKind::ALL {
            let name = |rest: &str| format!("{}{rest}", k.home_name());
            assert_eq!(k.profile_number(&name("-profile-2")), Some(2));
            assert_eq!(k.profile_number(&name("-profile-255")), Some(255));
            for rest in ["", ".lock", "-profile", "-profile-", "-profile-2.lock", "-profile-2x", "-profile-x2", "-profile-+2", "-profile--2", "-profile-0", "-profile-02", "-profile-256", "-profile-2 ", "-shared", ".json"] {
                assert_eq!(k.profile_number(&name(rest)), None, "{}", name(rest));
            }
            for other in AgentKind::ALL.into_iter().filter(|o| *o != k) {
                assert_eq!(other.profile_number(&name("-profile-2")), None);
            }
            assert_eq!(k.profile_of(&Path::new("/h").join(name("-profile-7"))), Some(7));
            assert_eq!(k.profile_of(Path::new("/")), None);
        }
    }

    #[test]
    fn agent_homes_lists_directories_and_links_to_them_by_number() {
        let home = crate::test_env::TempDir::new("agent-homes");
        let at = |n: String| home.path().join(n);
        for k in AgentKind::ALL {
            let name = k.home_name();
            assert!(k.profile_dirs(home.path()).is_empty());
            for rest in ["", "-profile-10", "-profile-2", "-profile-2.lock", "-profile-", "-profile-2x"] {
                std::fs::create_dir(at(format!("{name}{rest}"))).unwrap();
            }
            std::fs::write(at(format!("{name}-profile-3")), "").unwrap();
            std::os::unix::fs::symlink(at(format!("{name}-profile-2")), at(format!("{name}-profile-4"))).unwrap();
            std::os::unix::fs::symlink(at("nowhere".into()), at(format!("{name}-profile-5"))).unwrap();
            let want = [2, 4, 10].map(|n| (n, at(format!("{name}-profile-{n}"))));
            assert_eq!(k.profile_dirs(home.path()), want);
        }
        assert!(AgentKind::Claude.profile_dirs(&at("nowhere".into())).is_empty());
    }
}
