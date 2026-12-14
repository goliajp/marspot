//! Replacing an agent's settings file whole, through the link to it.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// One writer at a time in this process: the shared-settings watch, the
/// status-line hook and the peer-bus config writers can all reach the
/// same file from different threads.
static WRITING: Mutex<()> = Mutex::new(());
static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

/// Replace the file's contents, keeping it the same file.
///
/// The profiles' `settings.json` are symlinks to one shared file;
/// renaming onto the link path would replace the link itself, so the
/// caller passes the canonical path and the temp file is made beside
/// it.  Each call has a temp file of its own, written to disk before the
/// rename, so a reader of the file only ever sees one whole text.
pub(crate) fn write_through_symlink(path: &Path, text: &str) -> std::io::Result<()> {
    replace(path, None, text, || Ok(())).map(|_| ())
}

/// `f` with every link on the way followed, also one that leads to a
/// file not made yet, so that no writer puts a file in a link's place;
/// None when a directory on the way is missing or the links loop.
pub(crate) fn resolved(f: &Path) -> Option<std::path::PathBuf> {
    let mut f = f.to_path_buf();
    for _ in 0..8 {
        if let Ok(real) = f.canonicalize() {
            return Some(real);
        }
        match fs::read_link(&f) {
            // a relative target is relative to the link's directory
            Ok(to) => f = f.parent()?.join(to),
            Err(_) => return Some(f.parent()?.canonicalize().ok()?.join(f.file_name()?)),
        }
    }
    None
}

/// What `replace_unless_changed` found.
#[derive(Debug, PartialEq)]
pub(crate) enum Replaced {
    Done,
    /// Another writer changed the file since it was read: what it holds
    /// now, None when it is gone.  The file is left as it is.
    Changed(Option<String>),
}

/// Replace the file's contents as `write_through_symlink` does, unless
/// it no longer holds `read` (None: it did not exist), the text the new
/// one was made from.  Claude Code writes these files too, and a key it
/// added after `read` would be lost to the rename.  The file is read
/// again just before the rename, so the window left is that of one read.
/// `first` runs once the new text is on disk, before that read; when it
/// fails the file is left as it is.
pub(crate) fn replace_unless_changed(path: &Path, read: Option<&str>, text: &str, first: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<Replaced> {
    replace(path, Some(read), text, first)
}

fn replace(path: &Path, expect: Option<Option<&str>>, text: &str, first: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<Replaced> {
    let _one = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let dir = path.parent().unwrap_or(Path::new("."));
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".marspot-settings-{}-{n}.tmp", std::process::id()));
    let written = write_synced(&tmp, path, text).and_then(|()| {
        first()?;
        #[cfg(test)]
        BEFORE_RENAME.with(|h| {
            if let Some(change) = h.borrow_mut().as_mut() {
                change(path);
            }
        });
        if let Some(read) = expect {
            let now = match fs::read_to_string(path) {
                Ok(now) => Some(now),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            if now.as_deref() != read {
                return Ok(Replaced::Changed(now));
            }
        }
        super::model_guard::note_own_write(path, text);
        fs::rename(&tmp, path).map(|()| Replaced::Done)
    });
    if !matches!(written, Ok(Replaced::Done)) {
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
thread_local! {
    /// Run between writing the temp file and the check before the rename,
    /// as another writer changing the file in that window would be.
    pub(crate) static BEFORE_RENAME: std::cell::RefCell<Option<Box<dyn FnMut(&Path)>>> = const { std::cell::RefCell::new(None) };
}

fn write_synced(tmp: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
    if let Ok(md) = fs::metadata(path) {
        f.set_permissions(md.permissions())?;
    }
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_changed_since_it_was_read_is_left_as_it_is() {
        let d = std::env::temp_dir().join(format!("marspot-settings-race-{}", marspot_peer::rand::hex(6)));
        fs::create_dir_all(&d).unwrap();
        let file = d.join("settings.json");
        fs::write(&file, "{\"a\": 1}").unwrap();
        let changed = Replaced::Changed(Some("{\"a\": 1}".into()));
        assert_eq!(replace_unless_changed(&file, Some("{}"), "{\"b\": 2}", || Ok(())).unwrap(), changed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"a\": 1}");
        assert_eq!(replace_unless_changed(&file, None, "{}", || Ok(())).unwrap(), changed, "it was read as missing");
        let refused = replace_unless_changed(&file, Some("{\"a\": 1}"), "{\"b\": 2}", || Err(std::io::Error::other("no")));
        assert!(refused.is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"a\": 1}");
        assert_eq!(replace_unless_changed(&file, Some("{\"a\": 1}"), "{\"b\": 2}", || Ok(())).unwrap(), Replaced::Done);
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"b\": 2}");
        let gone = d.join("gone.json");
        assert_eq!(replace_unless_changed(&gone, Some("{}"), "{}", || Ok(())).unwrap(), Replaced::Changed(None));
        assert!(!gone.exists());
        assert_eq!(replace_unless_changed(&gone, None, "{}", || Ok(())).unwrap(), Replaced::Done);
        let tmps = fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")).count();
        assert_eq!(tmps, 0, "no temp file is left behind");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn writers_on_many_threads_each_leave_a_whole_text_and_no_temp_file() {
        let d = std::env::temp_dir().join(format!("marspot-settings-write-{}", marspot_peer::rand::hex(6)));
        fs::create_dir_all(&d).unwrap();
        let file = d.join("settings.json");
        fs::write(&file, "{}").unwrap();
        let texts: Vec<String> = (0..8).map(|i| format!("{{\n  \"n\": {i},\n  \"pad\": \"{}\"\n}}\n", "x".repeat(64 * 1024))).collect();
        std::thread::scope(|s| {
            for t in &texts {
                let file = &file;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_through_symlink(file, t).unwrap();
                    }
                });
            }
            let reader = s.spawn(|| {
                for _ in 0..400 {
                    let now = fs::read_to_string(&file).unwrap();
                    assert!(now == "{}" || texts.contains(&now), "a text no writer wrote: {} bytes", now.len());
                }
            });
            reader.join().unwrap();
        });
        let left: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("settings.json")], "no temp file is left behind");
        fs::remove_dir_all(&d).unwrap();
    }
}
