//! The Claude Code settings files in which `crossSessionInbound` was
//! once there, by marspot's hand or the person's: in such a file an
//! absent key means it was taken out, and marspot leaves it out.
//!
//! A file is known by its resolved path, so a rewrite through a new
//! inode is the same file and profiles linked to one file share a line.
//! The line is on disk just before the key is: a crash between the two
//! leaves the key out rather than adding it a second time.

use std::io::Write;
use std::path::{Path, PathBuf};

const HEADER: &str = "# marspot claude-inbound 1";
/// Files listed at most; past it one that is gone makes room, and
/// while none is gone a new file is not written.
const CAP: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mark {
    /// The key was there once, or is about to be written.
    Seen,
    /// marspot tried to write the key and knows that it did not.
    Unwritten,
}

impl Mark {
    fn word(self) -> &'static str {
        match self {
            Mark::Seen => "seen",
            Mark::Unwritten => "unwritten",
        }
    }
}

/// The record as read at the start of a pass.
pub(super) struct Seen {
    file: PathBuf,
    /// Or why it cannot be read: nothing is added then.
    lines: Result<Vec<(Mark, PathBuf)>, String>,
}

impl Seen {
    /// A missing file is an empty record.  A line whose file's
    /// directory went while the directory above it stays goes too: a
    /// profile made again under that name is a new one.
    pub(super) fn load(file: &Path) -> Seen {
        let mut seen = Seen::read(file);
        if let Ok(lines) = &seen.lines {
            let kept: Vec<_> = lines.iter().filter(|(_, p)| !gone(p)).cloned().collect();
            if kept.len() != lines.len() && write_record(file, &kept).is_ok() {
                seen.lines = Ok(kept);
            }
        }
        seen
    }

    fn read(file: &Path) -> Seen {
        let lines = match std::fs::read_to_string(file) {
            Ok(text) => parse(&text).ok_or_else(|| "not a record marspot wrote".to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        };
        Seen { file: file.to_path_buf(), lines: lines.map_err(|why| format!("{}: {why}", file.display())) }
    }

    /// What the record says of `path`, or why it says nothing.
    pub(super) fn get(&self, path: &Path) -> Result<Option<Mark>, String> {
        let lines = self.lines.as_ref().map_err(String::clone)?;
        Ok(lines.iter().find(|(_, p)| p == path).map(|(m, _)| *m))
    }

    /// `path` marked and the record on disk, or why it is not; what it
    /// said before then still holds.
    pub(super) fn set(&mut self, path: &Path, mark: Mark) -> Result<(), String> {
        let mut lines = self.lines.clone()?;
        match lines.iter_mut().find(|(_, p)| p == path) {
            Some((m, _)) if *m == mark => return Ok(()),
            Some((m, _)) => *m = mark,
            None => {
                if path.to_str().is_none_or(|p| p.contains('\n')) {
                    return Err("a path the record cannot hold".to_string());
                }
                if lines.len() >= CAP {
                    let gone = lines.iter().position(|(_, p)| !p.exists()).ok_or("the record is full")?;
                    lines.remove(gone);
                }
                lines.push((mark, path.to_path_buf()));
            }
        }
        let saved = save(&self.file, &lines);
        // once renamed the new lines are what the disk says, a failed
        // sync of the directory after it notwithstanding
        if !matches!(saved, Err(Save::Write(_))) {
            self.lines = Ok(lines);
        }
        saved.map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

/// The directory of settings file `p` is gone and the one above it is not.
fn gone(p: &Path) -> bool {
    p.parent().is_some_and(|d| !d.exists() && d.parent().is_some_and(Path::exists))
}

/// None when any line is not one `save` writes.
fn parse(text: &str) -> Option<Vec<(Mark, PathBuf)>> {
    let mut lines = text.strip_suffix('\n')?.split('\n');
    if lines.next() != Some(HEADER) {
        return None;
    }
    lines
        .map(|l| {
            let (word, path) = l.split_once('\t')?;
            let mark = [Mark::Seen, Mark::Unwritten].into_iter().find(|m| m.word() == word)?;
            path.starts_with('/').then(|| (mark, PathBuf::from(path)))
        })
        .collect()
}

enum Save {
    /// Before the rename: the record on disk is as it was.
    Write(std::io::Error),
    /// After it.
    Sync(std::io::Error),
}

impl std::fmt::Display for Save {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Save::Write(e) => e.fmt(f),
            Save::Sync(e) => write!(f, "saved, its directory not synced: {e}"),
        }
    }
}

fn save(file: &Path, lines: &[(Mark, PathBuf)]) -> Result<(), Save> {
    write_record(file, lines).map_err(Save::Write)?;
    // the rename too, before the settings file's own
    std::fs::File::open(file.parent().unwrap_or(Path::new("."))).and_then(|d| d.sync_all()).map_err(Save::Sync)
}

fn write_record(file: &Path, lines: &[(Mark, PathBuf)]) -> std::io::Result<()> {
    let mut text = format!("{HEADER}\n");
    for (mark, path) in lines {
        text.push_str(&format!("{}\t{}\n", mark.word(), path.display()));
    }
    let tmp = file.with_extension("tsv.new");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-seen-{}", marspot_peer::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_mark_is_read_back_and_a_damaged_record_says_nothing() {
        let d = dir();
        let file = d.join("seen.tsv");
        let (a, b) = (Path::new("/h/one/settings.json"), Path::new("/h/a\tb/settings.json"));
        let mut seen = Seen::load(&file);
        assert_eq!(seen.get(a), Ok(None));
        seen.set(a, Mark::Seen).unwrap();
        seen.set(b, Mark::Unwritten).unwrap();
        seen.set(b, Mark::Seen).unwrap();
        seen.set(b, Mark::Unwritten).unwrap();
        let again = Seen::load(&file);
        assert_eq!((again.get(a), again.get(b)), (Ok(Some(Mark::Seen)), Ok(Some(Mark::Unwritten))));

        let whole = std::fs::read_to_string(&file).unwrap();
        for damaged in ["", "\n", "seen\t/x\n", &whole[..whole.len() - 1], &whole.replace("unwritten", "later"), &format!("{whole}\n")] {
            std::fs::write(&file, damaged).unwrap();
            let mut seen = Seen::load(&file);
            assert!(seen.get(a).is_err(), "{damaged:?}");
            assert!(seen.set(a, Mark::Seen).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged, "left for a person to look at");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_full_record_drops_only_a_file_that_is_gone() {
        let d = dir();
        let file = d.join("seen.tsv");
        let here: Vec<PathBuf> = (0..CAP).map(|i| d.join(format!("s{i}"))).collect();
        for p in &here {
            std::fs::write(p, "").unwrap();
        }
        write_record(&file, &here.iter().map(|p| (Mark::Seen, p.clone())).collect::<Vec<_>>()).unwrap();
        let new = d.join("new");
        assert!(Seen::load(&file).set(&new, Mark::Seen).is_err());
        assert_eq!(Seen::load(&file).get(&here[7]), Ok(Some(Mark::Seen)));
        std::fs::remove_file(&here[7]).unwrap();
        Seen::load(&file).set(&new, Mark::Seen).unwrap();
        let seen = Seen::load(&file);
        assert_eq!((seen.get(&here[7]), seen.get(&here[8]), seen.get(&new)), (Ok(None), Ok(Some(Mark::Seen)), Ok(Some(Mark::Seen))));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
