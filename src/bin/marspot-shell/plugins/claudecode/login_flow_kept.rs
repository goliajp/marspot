//! The panes in a login flow, kept across a restart of the shell: the
//! hold past a login lasts up to [`super::UNREAD_S`], and what the
//! record shows of it is over after two minutes.

use super::*;

/// The file in the plugin's state directory the logins are kept in.
const FILE: &str = "logins.tsv";

impl Logins {
    /// One line per pane, in pane order.
    fn encode(&self) -> String {
        let mut on: Vec<_> = self.on.iter().map(|(&sid, &e)| (sid, e)).collect();
        marspot_sort::all(&mut on);
        let line = |(sid, (since, by, profile, done)): (u64, (i64, &str, u8, Option<i64>))| {
            let done = done.map_or_else(|| "-".to_string(), |d| d.to_string());
            format!("{sid}\t{since}\t{by}\t{profile}\t{done}\n")
        };
        on.into_iter().map(line).collect()
    }

    /// What `encode` wrote.  A line that does not read is dropped;
    /// columns past the fifth, which a later version may add, are not read.
    fn decode(&mut self, text: &str) {
        for l in text.lines() {
            let f: Vec<&str> = l.split('\t').take(5).collect();
            let [sid, since, by, profile, done] = f[..] else { continue };
            let by = match by {
                "records" => "records",
                "process" => "process",
                "screen" => "screen",
                _ => continue,
            };
            let (Ok(sid), Ok(since), Ok(profile)) = (sid.parse::<u64>(), since.parse::<i64>(), profile.parse::<u8>()) else { continue };
            let done = if done == "-" { None } else if let Ok(d) = done.parse::<i64>() { Some(d) } else { continue };
            self.on.insert(sid, (since, by, profile, done));
        }
        self.written = self.encode();
    }
}

impl ClaudecodePlugin {
    pub(in crate::plugins::claudecode) fn load_logins(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = fs::read_to_string(dir.join(FILE)) {
            self.rules.logins.decode(&text);
        }
    }

    /// The logins written when they changed since the last write.
    pub(in crate::plugins::claudecode) fn persist_logins(&mut self, host: &dyn PluginHost) {
        let text = self.rules.logins.encode();
        if text == self.rules.logins.written {
            return;
        }
        let Ok(dir) = host.state_dir() else { return };
        match crate::plugins::handoff::write_atomic(&dir.join(FILE), text.as_bytes()) {
            Ok(()) => self.rules.logins.written = text,
            Err(e) => host.log(LogLevel::Warn, "alloc.logins_persist_failed", &format!("{e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_with_a_column_more_is_read_by_its_first_five() {
        let mut logins = Logins::default();
        logins.decode("7\t100\tprocess\t2\t-\tnext\n9\t200\tscreen\t3\t260\n");
        assert_eq!(logins.encode(), "7\t100\tprocess\t2\t-\n9\t200\tscreen\t3\t260\n");
    }
}
