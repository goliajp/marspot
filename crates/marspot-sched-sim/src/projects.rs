//! Working directories as project numbers: `proj-01`, `proj-02` … in
//! the order first seen.  The table of numbers and paths is
//! `projects.tsv` next to the trace and is the only place a path is
//! written; the trace has only the numbers.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub struct Projects {
    path: PathBuf,
    ids: BTreeMap<String, String>,
    changed: bool,
}

impl Projects {
    /// The table kept at `path`, or an empty one.
    pub fn load(path: &Path) -> Projects {
        let text = fs::read_to_string(path).unwrap_or_default();
        let ids = text.lines().filter_map(|l| l.split_once('\t')).map(|(id, dir)| (dir.to_string(), id.to_string())).collect();
        Projects { path: path.to_path_buf(), ids, changed: false }
    }

    pub fn id(&mut self, dir: &str) -> String {
        if let Some(id) = self.ids.get(dir) {
            return id.clone();
        }
        let id = format!("proj-{:02}", self.ids.len() + 1);
        self.ids.insert(dir.to_string(), id.clone());
        self.changed = true;
        id
    }

    pub fn save(&self) -> io::Result<()> {
        if !self.changed {
            return Ok(());
        }
        let mut rows: Vec<(&String, &String)> = self.ids.iter().map(|(d, i)| (i, d)).collect();
        marspot_sort::all(&mut rows);
        let text: String = rows.iter().map(|(i, d)| format!("{i}\t{d}\n")).collect();
        fs::write(&self.path, text)
    }
}
