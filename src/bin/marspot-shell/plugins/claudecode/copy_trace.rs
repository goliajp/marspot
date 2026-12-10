//! Whether claude took the Enter that copies a session to the account
//! it now runs under, judged from the copy rather than from the pane.
//!
//! Claude creates the copy as a new transcript in the project's folder
//! under the new profile the moment the Enter lands, its first line a
//! `session-owner` record naming the account, and fills it as it reads
//! the old one; it draws nothing until the copy is written, which for a
//! session of a few MB is more than a second or two.  Every new claude
//! transcript opens with an owner record, and every profile shares one
//! projects folder, so another pane starting a session on that account
//! in the same project writes one too: the copy is the new transcript
//! whose opening lines also say it was forked from this pane's session
//! (`"forkedFrom":{"sessionId":<the old session>}`, on its third line).

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::plugins::pty_op::answer::Witness;

/// How soon after the Enter the copy appears.  Claude creates it before
/// it writes a byte of the session into it, so its size does not move
/// this; the bound is generous against a slow disk.  A copy that never
/// appears ends the switch as not answered, with the pane unlocked.
pub(in crate::plugins) const COPY_SHOWS_WITHIN: Duration = Duration::from_secs(15);

/// The most of a transcript's head read to find its owner and fork
/// records: they open the file, and a copy runs to megabytes that this
/// runs on the plugin thread to look at.  Until the line naming the fork
/// is whole within it, the transcript is not yet the copy.
const HEAD: u64 = 256 * 1024;

#[derive(Clone)]
pub(in crate::plugins) struct CopyTrace {
    /// The project's transcript folder under the new profile.
    dir: PathBuf,
    /// The new profile's account id.
    owner: String,
    /// The session being moved: the copy names it as forked from.
    from: String,
    /// The transcripts in `dir` when the Enter went in.
    before: Arc<Mutex<Option<HashSet<OsString>>>>,
}

impl CopyTrace {
    pub(in crate::plugins) fn new(dir: PathBuf, owner: String, from: String) -> Self {
        Self { dir, owner, from, before: Arc::new(Mutex::new(None)) }
    }

    /// The trace of moving session `uuid`, recorded under `config`, to
    /// profile `to` under `home`; `None` when its transcript is not found
    /// or the new profile's account is not known.
    pub(in crate::plugins) fn of(home: &Path, to: u8, config: &Path, uuid: &str) -> Option<Self> {
        let transcript = crate::plugins::handoff::history::claude_transcript(config, uuid)?;
        let project = transcript.parent()?.file_name()?;
        let profile = super::super::profiles::profile_dir(home, to);
        let login = std::fs::read_to_string(profile.join(".claude.json")).ok()?;
        let owner = marspot_usage_claude::dirs::account_id_in(&login)?;
        Some(Self::new(profile.join("projects").join(project), owner, uuid.to_string()))
    }

    /// Note what is in the folder now: the Enter goes in next.
    pub(in crate::plugins) fn arm(&self) {
        *self.before.lock().unwrap() = Some(self.names());
    }

    /// A transcript new since [`Self::arm`] that is this session's copy.
    pub(in crate::plugins) fn taken(&self) -> bool {
        let before = self.before.lock().unwrap();
        let Some(before) = before.as_ref() else { return false };
        self.names().iter().filter(|n| !before.contains(*n)).any(|n| self.is_copy(&self.dir.join(n)))
    }

    pub(in crate::plugins) fn witness(&self) -> Witness {
        let me = self.clone();
        Witness {
            taken: Arc::new(move || me.taken()),
            within: COPY_SHOWS_WITHIN,
            what: format!("copy of the session in {}", self.dir.display()),
        }
    }

    fn names(&self) -> HashSet<OsString> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return HashSet::new() };
        rd.flatten().map(|e| e.file_name()).filter(|n| Path::new(n).extension().is_some_and(|x| x == "jsonl")).collect()
    }

    /// Its first line is the new account's owner record, and a whole
    /// line after it names this session as the one it was forked from.
    fn is_copy(&self, path: &Path) -> bool {
        let mut head = Vec::new();
        let Ok(f) = std::fs::File::open(path) else { return false };
        if f.take(HEAD).read_to_end(&mut head).is_err() {
            return false;
        }
        let text = String::from_utf8_lossy(&head);
        // the last line may still be being written
        let mut whole = text.split_inclusive('\n').filter(|l| l.ends_with('\n'));
        let Some(Ok(first)) = whole.next().map(marspot_json::parse) else { return false };
        if first.str_at("type") != Some("session-owner") || first.str_at("accountUuid") != Some(&self.owner) {
            return false;
        }
        whole.filter(|l| l.contains("\"forkedFrom\"")).filter_map(|l| marspot_json::parse(l).ok()).any(|v| {
            v.at(&["forkedFrom", "sessionId"]).and_then(marspot_json::Value::str) == Some(self.from.as_str())
        })
    }
}
