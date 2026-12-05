//! Which files the rules read, and with what scope: every Rust source of
//! the product (the root package, every crate but the system bindings,
//! which declare these calls and make none, and the Rust under `apps/`),
//! and the build scripts, examples, benches and fuzz targets, less what
//! only tests compile.  A file is a test's when a `#[cfg(test)]` module declaration
//! names it (or a directory module it lies in), or it starts
//! `#![cfg(test)]`; its name says nothing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::scan::{Scope, production, test_attr};

/// Directories no source of ours is in.
const SKIP_DIRS: &[&str] = &["target", "node_modules", "build", ".git", ".gradle", "Pods", "DerivedData"];

fn collect(dir: &Path, scope: Scope, out: &mut Vec<(PathBuf, Scope)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if p.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                collect(&p, scope, out);
            }
        } else if name.ends_with(".rs") {
            out.push((p, scope));
        }
    }
}

/// The `.rs` files directly in `dir`: a crate's build script and what
/// it includes.
fn top_level(dir: &Path, out: &mut Vec<(PathBuf, Scope)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_file() && p.extension().is_some_and(|x| x == "rs") {
            out.push((p, Scope::Tool));
        }
    }
}

/// Every package directory: the root and each crate but the bindings.
fn packages(root: &Path) -> Vec<PathBuf> {
    let mut crates: Vec<PathBuf> = std::fs::read_dir(root.join("crates")).unwrap().map(|e| e.unwrap().path()).collect();
    crates.extend(std::fs::read_dir(root.join("crates/ui")).unwrap().map(|e| e.unwrap().path()));
    crates.retain(|c| !c.ends_with("marspot-sys") && c.join("Cargo.toml").is_file());
    crates.insert(0, root.to_path_buf());
    crates
}

/// `(path from the repo root, production text, scope)` of every file
/// the rules read.
pub fn sources(root: &Path) -> Vec<(String, String, Scope)> {
    let mut found = Vec::new();
    for pkg in packages(root) {
        collect(&pkg.join("src"), Scope::Product, &mut found);
        top_level(&pkg, &mut found);
        for d in ["examples", "benches", "fuzz"] {
            collect(&pkg.join(d), Scope::Tool, &mut found);
        }
    }
    collect(&root.join("apps"), Scope::Product, &mut found);
    let texts: Vec<(PathBuf, String)> = found.iter().map(|(p, _)| (p.clone(), std::fs::read_to_string(p).unwrap())).collect();
    let tests = TestOnly::of(&texts);
    texts
        .iter()
        .zip(&found)
        .filter(|((p, _), _)| !tests.covers(p))
        .map(|((p, t), (_, scope))| (p.strip_prefix(root).unwrap().to_string_lossy().into_owned(), production(t), *scope))
        .collect()
}

/// The files and module directories only tests compile.
#[derive(Default)]
pub struct TestOnly {
    files: HashSet<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl TestOnly {
    /// A module a test module declares, in a file or inline, is a
    /// test's too, however it is declared itself: marking repeats until
    /// nothing new is marked.
    pub fn of(texts: &[(PathBuf, String)]) -> TestOnly {
        let mut t = TestOnly::default();
        loop {
            let before = t.files.len();
            for (path, text) in texts {
                t.read(path, text);
            }
            if t.files.len() == before {
                return t;
            }
        }
    }

    fn read(&mut self, path: &Path, text: &str) {
        let first = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//"));
        if first.is_some_and(|l| l.replace(' ', "").starts_with("#![cfg(test)]")) {
            self.mark(path.to_path_buf());
        }
        let whole = self.covers(path);
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let Some((mut attrs, name, inline)) = declared(l) else { continue };
            attrs.extend(lines[..i].iter().rev().map(|l| l.trim()).take_while(|l| l.starts_with("#[") && l.ends_with(']')));
            if !whole && !attrs.iter().any(|a| test_attr(a)) {
                continue;
            }
            let dir = path.parent().unwrap();
            let base = if is_root(path) { dir.to_path_buf() } else { dir.join(path.file_stem().unwrap()) };
            match attrs.iter().find_map(|a| path_attr(a)) {
                Some(rel) if !inline => self.mark(dir.join(rel)),
                // an inline module's own files are found in a directory of its name
                _ if inline => self.mark(base.join(format!("{name}.rs"))),
                _ => {
                    self.mark(base.join(format!("{name}.rs")));
                    self.mark(base.join(name).join("mod.rs"));
                }
            }
        }
    }

    fn mark(&mut self, file: PathBuf) {
        let dir = if file.ends_with("mod.rs") { file.parent().unwrap().to_path_buf() } else { file.with_extension("") };
        if self.files.insert(file) {
            self.dirs.push(dir);
        }
    }

    pub fn covers(&self, p: &Path) -> bool {
        self.files.contains(p) || self.dirs.iter().any(|d| p.starts_with(d))
    }
}

/// A module declaration on `line`, whatever its visibility: the
/// attributes written before it on the line, its name, and whether its
/// body follows inline.
fn declared(line: &str) -> Option<(Vec<&str>, &str, bool)> {
    let mut t = line.trim();
    let mut attrs = Vec::new();
    while t.starts_with("#[") {
        let (a, rest) = t.split_at(t.find(']')? + 1);
        attrs.push(a);
        t = rest.trim_start();
    }
    let t = match t.strip_prefix("pub(") {
        Some(rest) => rest.split_once(") ")?.1,
        None => t.strip_prefix("pub ").unwrap_or(t),
    };
    let rest = t.strip_prefix("mod ")?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
    let (name, after) = rest.split_at(end);
    let inline = match after.trim_start().chars().next()? {
        ';' => false,
        '{' => true,
        _ => return None,
    };
    (!name.is_empty()).then_some((attrs, name, inline))
}

fn path_attr(attr: &str) -> Option<&str> {
    let rest = attr.strip_prefix("#[path")?.trim_start().strip_prefix('=')?.trim_start().strip_prefix('"')?;
    rest.split_once('"').map(|(p, _)| p)
}

/// A file whose `mod x;` is found beside it rather than below it.
fn is_root(p: &Path) -> bool {
    let name = p.file_name().unwrap().to_string_lossy();
    let parent = p.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    ["mod.rs", "lib.rs", "main.rs", "build.rs"].contains(&name.as_ref()) || ["bin", "examples", "benches"].contains(&parent.as_str())
}
