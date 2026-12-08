//! Claude usage passes over stand-ins for curl and the keychain, each
//! written out as the feed the rest of the shell reads.  What an account
//! is answered, and the login stored for it, can change between two
//! requests of one pass.

use std::path::{Path, PathBuf};

use marspot_usage_claude::login::with_keychain;

use super::auth::Clock;
use super::feed::{iso_utc, Account};
use super::{claude, http};

pub(in crate::plugins) struct Passes {
    home: PathBuf,
    dir: PathBuf,
    feed: PathBuf,
    pub(super) held: Vec<Account>,
    /// The `claude` asked about each login; none at first.
    cli: Option<PathBuf>,
}

fn script(at: &Path, body: &str) {
    std::fs::write(at, body).unwrap();
    std::fs::set_permissions(at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

impl Passes {
    /// Over the profiles under `home`, the feed written to `feed`; the
    /// stand-ins live in `dir`.
    pub(in crate::plugins) fn new(home: &Path, dir: &Path, feed: &Path) -> Passes {
        std::fs::create_dir_all(dir).unwrap();
        let curl = format!(
            "#!/bin/sh\nc=$(cat)\nfor f in '{d}'/answer-*; do\n  t=${{f##*/answer-}}\n\
             \x20 case \"$c\" in *\"Bearer $t\\\"\"*) echo \"$t\" >> '{d}/asked'; cat \"$f\"; exit 0 ;; esac\ndone\nexit 7\n",
            d = dir.display()
        );
        script(&dir.join("curl"), &curl);
        script(&dir.join("security"), "#!/bin/sh\nexit 44\n");
        Passes { home: home.into(), dir: dir.into(), feed: feed.into(), held: Vec::new(), cli: None }
    }

    /// Profile `n` is logged in with `token`, which ends at `ends`.
    pub(in crate::plugins) fn login(&self, n: u8, token: &str, ends: i64) {
        let login = format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}","expiresAt":{}}}}}"#, ends * 1000);
        std::fs::write(self.home.join(format!(".claude-profile-{n}/.credentials.json")), login).unwrap();
    }

    /// Profile `n` is logged in with `token`, stored with no end.
    pub(super) fn login_without_end(&self, n: u8, token: &str) {
        let login = format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}"}}}}"#);
        std::fs::write(self.home.join(format!(".claude-profile-{n}/.credentials.json")), login).unwrap();
    }

    /// No login is stored for profile `n` any more.
    pub(in crate::plugins) fn logout(&self, n: u8) {
        std::fs::remove_file(self.home.join(format!(".claude-profile-{n}/.credentials.json"))).unwrap();
    }

    /// The keychain answers every read with exit code `code` from now on;
    /// 44, as at the start, is that it has no such item.
    pub(in crate::plugins) fn keychain_exits(&self, code: i32) {
        script(&self.dir.join("security"), &format!("#!/bin/sh\nexit {code}\n"));
    }

    /// From now on `claude auth status --json` prints `status`.
    pub(super) fn cli_says(&mut self, status: &str) {
        let bin = self.dir.join("claude");
        let asked = self.dir.join("cli-asked");
        script(&bin, &format!("#!/bin/sh\necho x >> '{}'\ncat <<'EOF'\n{status}\nEOF\n", asked.display()));
        self.cli = Some(bin);
    }

    /// How many times the `claude` of [`Self::cli_says`] was run.
    pub(super) fn cli_asked(&self) -> usize {
        std::fs::read_to_string(self.dir.join("cli-asked")).map_or(0, |t| t.lines().count())
    }

    /// The app starts again: what it holds is what the feed has.
    pub(super) fn restart(&mut self) {
        self.held = super::feed_load::load(&std::fs::read_to_string(&self.feed).unwrap());
    }

    /// `token` is refused with `status` from now on.
    pub(in crate::plugins) fn refuse(&self, token: &str, status: u16) {
        std::fs::write(self.dir.join(format!("answer-{token}")), format!("HTTP/2 {status} \r\n\r\n{{}}\n{status}")).unwrap();
    }

    /// `token` reads the week, the Fable week and the five hours, in
    /// percent, from now on; each ends well after `now`.
    pub(in crate::plugins) fn answer(&self, token: &str, week: u32, fable: u32, five: u32, now: i64) {
        let (hours, days) = (iso_utc(now + 3 * 3_600), iso_utc(now + 4 * 86_400));
        let body = format!(
            r#"{{"limits":[{{"kind":"session","percent":{five},"resets_at":"{hours}"}},{{"kind":"weekly_all","percent":{week},"resets_at":"{days}"}},{{"kind":"weekly_scoped","percent":{fable},"resets_at":"{days}","scope":{{"model":{{"display_name":"Fable"}}}}}}]}}"#
        );
        std::fs::write(self.dir.join(format!("answer-{token}")), format!("HTTP/2 200 \r\n\r\n{body}\n200")).unwrap();
    }

    /// One pass at `now`, its feed written.  `between` runs in the place
    /// of the time before a second look.
    pub(in crate::plugins) fn pass(&mut self, now: i64, between: impl Fn(&Passes)) {
        let held = std::mem::take(&mut self.held);
        let waits = self.dir.join("waits.json");
        let accounts = http::with_curl(self.dir.join("curl"), || {
            with_keychain(self.dir.join("security"), || {
                let mut clock = Clock::with_wait(now, |_| between(self));
                // the runner's own CLI is never asked
                claude::pass_by(&self.home, &waits, held, &mut clock, self.cli.as_deref())
            })
        });
        super::write("claude", &self.feed, &accounts, now);
        self.held = accounts;
    }

    /// The tokens sent so far, in order.
    pub(super) fn asked(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("asked")).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }
}
