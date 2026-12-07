// CARVE-OUT: pre-existing file: reading a codex pane's model from codex's rollout and config files; shrink on every touch
//! What model a codex pane is running, read off codex's own files.
//!
//! Two sources, in this order: the session's rollout (JSONL, appended
//! as the session runs) is the truth, and `config.toml` only answers
//! what a NEW session would start as — codex does not write the
//! model picker's choice back to it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub(super) fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
}

/// `model` and `model_reasoning_effort` from `~/.codex/config.toml`.
///
/// Read as text rather than parsed: the file is TOML with per-project
/// tables, and only two top-level scalars are wanted.  Stopping at the
/// first table header keeps a `[projects."…"]` section's own keys from
/// being mistaken for the globals.
pub(super) fn read_model_and_effort(home: &Path) -> (Option<String>, Option<String>) {
    let Ok(text) = std::fs::read_to_string(home.join("config.toml")) else {
        return (None, None);
    };
    let (mut model, mut effort) = (None, None);
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            break; // into per-project / per-feature tables
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let v = v.trim().trim_matches('"').to_string();
        match k.trim() {
            "model" => model = Some(v),
            "model_reasoning_effort" => effort = Some(v),
            _ => {}
        }
    }
    (model, effort)
}

/// The model and effort from the latest turn or settings change.
/// Settings are recorded as soon as the picker applies them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SessionFacts {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Read past the cheap tail when long tool output follows the last setting.
fn deep_fact_line(path: &std::path::Path) -> Option<String> {
    let len = std::fs::metadata(path).ok()?.len();
    let floor = len.saturating_sub(DEEP_SCAN_BYTES);
    let at = crate::plugins::handoff::history::last_line_with_any(
        path,
        &[br#""type":"turn_context""#, br#""thread_settings_applied""#],
        floor,
    )
    .ok()
    .flatten()?;
    let mut line = String::new();
    let _ = history_line_at(path, at, &mut line);
    (!line.is_empty()).then_some(line)
}

/// Read the single line starting at `at`.
fn history_line_at(path: &std::path::Path, at: u64, out: &mut String) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(at))?;
    let mut buf = Vec::new();
    BufReader::new(f.take(ROLLOUT_TAIL_BYTES)).read_until(b'\n', &mut buf)?;
    *out = String::from_utf8_lossy(&buf).trim_end().to_string();
    Ok(())
}

/// How far back a deep scan may look for a record.  A session that
/// goes this long without one has nothing to say about its model, and
/// the walk has to end somewhere.  Paid once per session: afterwards
/// the tail carries anything new.
const DEEP_SCAN_BYTES: u64 = 64 * 1024 * 1024;

/// The last line in `tail` that names the model.
pub(super) fn last_fact_line(tail: &str) -> Option<&str> {
    tail.lines()
        .rev()
        .find(|l| l.contains("\"turn_context\"") || l.contains("\"thread_settings_applied\""))
}

/// Scan a rollout's TAIL for the last record that names the model.
///
/// These files reach tens of megabytes — 63 MB in the field — so
/// reading one whole, per pane, every two seconds is out of the
/// question.  The last record is near the end by construction, and a
/// window that misses it just leaves the caller with what it had.
#[cfg(test)]
pub(crate) fn facts_from_tail(tail: &str, want_cwd: &str) -> Option<SessionFacts> {
    tail.lines()
        .rev()
        .find_map(|line| facts_from_line(line, Some(want_cwd)))
}

/// The model and effort one record names, when it is this pane's.
///
/// Deliberately not a JSON parse: this is a hot-ish path, the fields
/// are flat strings, and a format change should degrade to "no facts"
/// rather than to a wrong badge.  The two kinds spell the effort
/// differently — `effort` in a turn, `reasoning_effort` in a settings
/// record.
fn facts_from_line(line: &str, want_cwd: Option<&str>) -> Option<SessionFacts> {
    let effort_key = if line.contains("\"turn_context\"") {
        "effort"
    } else if line.contains("\"thread_settings_applied\"") {
        "reasoning_effort"
    } else {
        return None;
    };
    if let Some(cwd) = want_cwd
        && json_str_field(line, "cwd").as_deref() != Some(cwd)
    {
        return None;
    }
    Some(SessionFacts {
        model: json_str_field(line, "model"),
        effort: json_str_field(line, effort_key),
    })
}

/// The value of `"<key>":"<value>"`, first occurrence, no escapes.
pub(super) fn json_str_field(line: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let at = line.find(&pat)? + pat.len();
    let rest = &line[at..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// How much of a rollout's end to look at for the last `turn_context`.
///
/// One record is a few hundred bytes and the last one is at the end by
/// construction; this is slack for whatever trails it.  Reading the
/// file whole is not an option — 63 MB in the field.
const ROLLOUT_TAIL_BYTES: u64 = 256 * 1024;

/// Rollouts under `<home>/sessions`, newest write first.
///
/// By modification time across every day-directory, not by the date in
/// the path.  A session is a file that gets appended to for as long as
/// it is open, so the one a pane is running now can have been created
/// weeks ago — the reported pane's session was ten days old, and a
/// window of the last two day-directories matched it to a DIFFERENT
/// session that shared its working directory (2026-09-27).
///
/// The cost is one `stat` per rollout, on the rescan cadence rather
/// than the tick: 535 files here, measured at a few milliseconds.  The
/// caller reads only the first handful of tails.
pub(super) fn recent_rollouts(codex_home: &std::path::Path) -> Vec<PathBuf> {
    let mut out: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let sessions = codex_home.join("sessions");
    // sessions/YYYY/MM/DD/rollout-*.jsonl
    let mut days: Vec<PathBuf> = Vec::new();
    for y in read_dirs(&sessions) {
        for m in read_dirs(&y) {
            days.extend(read_dirs(&m));
        }
    }
    for day in &days {
        let Ok(rd) = std::fs::read_dir(day) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                continue;
            }
            if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                out.push((m, p));
            }
        }
    }
    marspot_sort::by_key(&mut out, |o| std::cmp::Reverse(o.0));
    out.into_iter().map(|(_, p)| p).collect()
}

fn read_dirs(at: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(at).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

/// Read the last `ROLLOUT_TAIL_BYTES` of a file as text.
pub(super) fn tail_of(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(ROLLOUT_TAIL_BYTES);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::with_capacity(ROLLOUT_TAIL_BYTES as usize);
    f.take(ROLLOUT_TAIL_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// A thread is authoritative; a directory is a heuristic for unbound panes.
#[derive(Eq, Hash, PartialEq)]
enum Lookup {
    Thread(String),
    Cwd(String),
}

/// Cache file discovery by account and lookup, and facts by rollout path.
#[derive(Default)]
pub(crate) struct RolloutIndex {
    bindings: HashMap<(PathBuf, Lookup), Discovery>,
    facts: HashMap<FactSource, (SystemTime, SessionFacts)>,
    deep_done: HashSet<FactSource>,
    deep: Option<(
        marspot_chan::Sender<DeepScan>,
        std::sync::Mutex<marspot_chan::Receiver<DeepScan>>,
    )>,
    deep_inflight: bool,
}

struct Discovery {
    searched: Instant,
    path: Option<PathBuf>,
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct FactSource {
    path: PathBuf,
    cwd: Option<String>,
}

struct DeepScan {
    source: FactSource,
    mtime: SystemTime,
    facts: Option<SessionFacts>,
}

impl RolloutIndex {
    const SEARCH_EVERY: Duration = Duration::from_secs(20);
    const CACHE_CAP: usize = 256;

    pub(super) fn begin_tick(&mut self) {
        // historical panes must not grow the caches for the life of the shell
        if self.bindings.len() >= Self::CACHE_CAP {
            self.bindings.clear();
            self.facts.clear();
            self.deep_done.clear();
        }
        let Some((_, rx)) = self.deep.as_ref() else { return };
        let rx = rx.lock().unwrap();
        while let Ok(scan) = rx.try_recv() {
            self.deep_inflight = false;
            if let Some(facts) = scan.facts {
                self.facts.entry(scan.source).or_insert((scan.mtime, facts));
            }
        }
    }

    pub(super) fn facts_for_pane(
        &mut self,
        home: &Path,
        cwd: Option<&str>,
        thread: Option<&str>,
    ) -> Option<SessionFacts> {
        let (lookup, cwd) = match thread {
            Some(thread) => (Lookup::Thread(thread.to_string()), None),
            None => (Lookup::Cwd(cwd?.to_string()), cwd),
        };
        let (path, mtime) = self.path(home, lookup, || match thread {
            Some(thread) => super::alloc_rollout::rollout_of_thread(home, thread)
                .or_else(|| rollout_named(&recent_rollouts(home), thread).cloned()),
            None => find_rollout_for_cwd(home, cwd?),
        })?;
        self.facts_from_known(FactSource { path, cwd: cwd.map(str::to_string) }, mtime)
    }

    pub(super) fn path_for_cwd(&self, home: &Path, cwd: &str) -> Option<&PathBuf> {
        self.bindings.get(&(home.to_path_buf(), Lookup::Cwd(cwd.to_string())))?.path.as_ref()
    }

    fn path(
        &mut self,
        home: &Path,
        lookup: Lookup,
        find: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<(PathBuf, SystemTime)> {
        let key = (home.to_path_buf(), lookup);
        if let Some(binding) = self.bindings.get(&key) {
            if let Some(path) = &binding.path
                && let Ok(mtime) = std::fs::metadata(path).and_then(|meta| meta.modified())
            {
                return Some((path.clone(), mtime));
            }
            if binding.searched.elapsed() < Self::SEARCH_EVERY {
                return None;
            }
        }
        let path = find();
        self.bindings.insert(key, Discovery { searched: Instant::now(), path: path.clone() });
        let path = path?;
        let mtime = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok()?;
        Some((path, mtime))
    }

    /// Read the cheap tail when a file changes. A backward scan is done
    /// off the tick and only once per source, since records are appended.
    fn facts_from_known(&mut self, source: FactSource, mtime: SystemTime) -> Option<SessionFacts> {
        if let Some((seen, facts)) = self.facts.get(&source)
            && *seen == mtime
        {
            return Some(facts.clone());
        }
        if let Some(facts) = tail_of(&source.path)
            .as_deref()
            .and_then(last_fact_line)
            .and_then(|line| facts_from_line(line, source.cwd.as_deref()))
        {
            self.facts.insert(source, (mtime, facts.clone()));
            return Some(facts);
        }
        if let Some((seen, facts)) = self.facts.get_mut(&source) {
            *seen = mtime;
            return Some(facts.clone());
        }
        if !self.deep_inflight && self.deep_done.insert(source.clone()) {
            self.scan(source, mtime);
        }
        None
    }

    fn scan(&mut self, source: FactSource, mtime: SystemTime) {
        let tx = self
            .deep
            .get_or_insert_with(|| {
                let (tx, rx) = marspot_chan::channel();
                (tx, std::sync::Mutex::new(rx))
            })
            .0
            .clone();
        self.deep_inflight = marspot_term::threads::Builder::new()
            .name("codex-rollout-scan".into())
            .spawn(move || {
                let facts = deep_fact_line(&source.path)
                    .and_then(|line| facts_from_line(&line, source.cwd.as_deref()));
                let _ = tx.send(DeepScan { source, mtime, facts });
            })
            .is_ok();
    }
}

pub(super) fn rollout_named<'a>(paths: &'a [PathBuf], thread: &str) -> Option<&'a PathBuf> {
    let suffix = format!("-{thread}.jsonl");
    paths.iter().find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&suffix)))
}

/// The newest rollout opened in `cwd`.
///
/// By the `session_meta` record every rollout opens with, which names
/// the directory the session was started in.  The head, not the tail:
/// a long session can put megabytes between the records that name a
/// directory, so asking the end of the file is both dearer and less
/// certain — and matching the wrong file is how a pane came to wear
/// another session's model (2026-09-27).
///
/// Newest write first with an early exit: a live session is being
/// appended to, so it is at the front and the walk stops on the first
/// file that matches.
fn find_rollout_for_cwd(codex_home: &std::path::Path, cwd: &str) -> Option<PathBuf> {
    recent_rollouts(codex_home)
        .into_iter()
        .take(40)
        .find(|p| session_cwd(p).as_deref() == Some(cwd))
}

/// The directory a rollout was opened in, from its first record.
fn session_cwd(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![0u8; SESSION_META_BYTES];
    let mut f = std::fs::File::open(path).ok()?;
    let n = f.read(&mut buf).ok()?;
    let head = String::from_utf8_lossy(&buf[..n]);
    let line = head.lines().next()?;
    line.contains("\"session_meta\"")
        .then(|| json_str_field(line, "cwd"))
        .flatten()
}

/// How much of a rollout's first line to read.  It carries the whole
/// system prompt, so it is tens of kilobytes; the fields wanted here
/// are at its front.
const SESSION_META_BYTES: usize = 64 * 1024;


/// The newest rollout opened in `cwd` — the same rule codex's own
/// `resume --last` uses.
pub(crate) fn newest_rollout_for_cwd(codex_home: &std::path::Path, cwd: &str) -> Option<PathBuf> {
    find_rollout_for_cwd(codex_home, cwd)
}

#[cfg(test)]
mod session_facts_tests {
    use super::{facts_from_tail, SessionFacts};

    /// Shape taken from a real rollout: `turn_context` carries cwd,
    /// model and effort in one record, which is why the last one is
    /// the whole answer.
    fn turn(cwd: &str, model: &str, effort: &str) -> String {
        format!(
            r#"{{"type":"turn_context","payload":{{"turn_id":"x","cwd":"{cwd}","model":"{model}","effort":"{effort}","summary":"auto"}}}}"#
        )
    }

    /// The shape codex writes the moment a model is picked, trimmed
    /// to the fields the badge reads.  Note `reasoning_effort` — the
    /// turn record spells the same thing `effort`.
    fn settings(cwd: &str, model: &str, effort: &str) -> String {
        format!(
            r#"{{"type":"event_msg","payload":{{"type":"thread_settings_applied","thread_id":"t","thread_settings":{{"model":"{model}","model_provider_id":"openai","cwd":"{cwd}","reasoning_effort":"{effort}"}}}}}}"#
        )
    }

    /// Picking a model takes effect before the next turn.
    ///
    /// Reported 2026-09-27: the picker said astra, the corner said
    /// luna.  The session had not taken a turn since the switch, so
    /// the newest turn record still named the old model — and with no
    /// turn record in the window at all, the badge fell through to a
    /// config file and named something the pane had never run.
    #[test]
    fn a_model_picked_since_the_last_turn_is_the_one_shown() {
        let tail = [
            turn("/w/a", "gpt-6-luna", "medium"),
            settings("/w/a", "gpt-6-astra", "medium"),
        ]
        .join("\n");
        assert_eq!(
            facts_from_tail(&tail, "/w/a"),
            Some(SessionFacts {
                model: Some("gpt-6-astra".into()),
                effort: Some("medium".into())
            })
        );
        // And a turn that comes after the switch is newer still.
        let tail = [tail, turn("/w/a", "gpt-6-astra", "high")].join("\n");
        assert_eq!(
            facts_from_tail(&tail, "/w/a"),
            Some(SessionFacts {
                model: Some("gpt-6-astra".into()),
                effort: Some("high".into())
            })
        );
    }

    /// A record further back than the cheap tail is still found.
    ///
    /// The reported session put megabytes of tool output between two
    /// of them, so its last 256 KiB named nothing and the file looked
    /// like it belonged to no pane at all (2026-09-27).
    #[test]
    fn a_record_beyond_the_tail_window_is_still_read() {
        let dir = std::env::temp_dir().join(format!("codex-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rollout-2026-09-17T03-13-37-x.jsonl");
        let filler = format!("{{\"type\":\"response_item\",\"pad\":\"{}\"}}\n", "y".repeat(4000));
        let mut body = settings("/w/a", "gpt-6-astra", "medium");
        body.push('\n');
        for _ in 0..100 {
            body.push_str(&filler); // ~400 KiB past the record
        }
        std::fs::write(&path, &body).unwrap();

        assert!(
            super::last_fact_line(&super::tail_of(&path).unwrap()).is_none(),
            "the cheap tail must not see it, or this test proves nothing"
        );
        let line = super::deep_fact_line(&path).expect("the deep scan finds it");
        assert_eq!(
            super::facts_from_line(&line, Some("/w/a")),
            Some(SessionFacts {
                model: Some("gpt-6-astra".into()),
                effort: Some("medium".into())
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The backward scan runs off the tick, and once per file ever.
    ///
    /// A scan of a file whose records sit past the tail window costs
    /// about as much as the whole hook budget (measured 68-103 ms, and
    /// 100 ms and 110 ms overshoots were logged the two times it
    /// shipped on the tick's own thread), so the tick asks for it and
    /// reads the answer on a later tick.  A file is asked about at
    /// most once either way: records are only appended, so whatever is
    /// written after a fruitless scan arrives in the tail, where
    /// reading it is cheap.
    #[test]
    fn a_backward_scan_runs_off_the_tick_and_once_per_file() {
        let home = std::env::temp_dir().join(format!("codex-budget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let day = home.join("sessions/2026/09/17");
        std::fs::create_dir_all(&day).unwrap();
        let filler = format!("{{\"type\":\"response_item\",\"pad\":\"{}\"}}\n", "y".repeat(4000));
        let write = |name: &str, cwd: &str| {
            let mut body = format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"{cwd}\"}}}}\n"
            );
            body.push_str(&settings(cwd, "gpt-6-astra", "medium"));
            body.push('\n');
            for _ in 0..100 {
                body.push_str(&filler); // ~400 KiB past the record
            }
            std::fs::write(day.join(name), body).unwrap();
        };
        write("rollout-a.jsonl", "/w/a");

        let mut idx = super::RolloutIndex::default();
        idx.begin_tick();
        assert_eq!(
            idx.facts_for_pane(&home, Some("/w/a"), None),
            None,
            "the tick that asks does not wait for the answer",
        );
        // The scan is a thread; give it its turn, the way later ticks do.
        let mut facts = None;
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            idx.begin_tick();
            facts = idx.facts_for_pane(&home, Some("/w/a"), None);
            if facts.is_some() {
                break;
            }
        }
        assert_eq!(
            facts,
            Some(SessionFacts {
                model: Some("gpt-6-astra".into()),
                effort: Some("medium".into())
            }),
            "a later tick reads what the scan found",
        );

        // Nothing to find, and looking again is the expensive mistake.
        std::fs::write(day.join("rollout-c.jsonl"), format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"/w/c\"}}}}\n{filler}"
        )).unwrap();
        idx.begin_tick();
        assert_eq!(idx.facts_for_pane(&home, Some("/w/c"), None), None, "no record to read");
        assert!(
            idx.deep_done.iter().any(|source| source.path == day.join("rollout-c.jsonl")),
            "and it is not asked about twice",
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A settings record belongs to its own pane, like a turn does.
    #[test]
    fn a_settings_record_from_another_pane_does_not_answer() {
        let tail = settings("/w/other", "gpt-6-astra", "high");
        assert_eq!(facts_from_tail(&tail, "/w/mine"), None);
    }

    #[test]
    fn the_last_turn_wins() {
        let tail = [
            turn("/w/a", "gpt-6-astra", "low"),
            r#"{"type":"response_item","payload":{}}"#.to_string(),
            turn("/w/a", "gpt-6-astra", "high"),
        ]
        .join("\n");
        assert_eq!(
            facts_from_tail(&tail, "/w/a"),
            Some(SessionFacts {
                model: Some("gpt-6-astra".into()),
                effort: Some("high".into())
            }),
            "a mid-session change is the point of reading this at all"
        );
    }

    /// Another pane's session must not answer for this one.  The
    /// rollouts all live in one directory; cwd is what tells them
    /// apart.
    #[test]
    fn a_different_cwd_is_a_different_pane() {
        let tail = turn("/w/other", "gpt-6-astra", "high");
        assert_eq!(facts_from_tail(&tail, "/w/mine"), None);
    }

    /// A window that missed the record, or a format that changed,
    /// leaves the caller with what it had — never with a wrong badge.
    #[test]
    fn nothing_recognisable_yields_nothing() {
        assert_eq!(facts_from_tail("", "/w/a"), None);
        assert_eq!(facts_from_tail("not json at all\nnor this", "/w/a"), None);
        assert_eq!(
            facts_from_tail(r#"{"type":"turn_context","payload":{"cwd":"/w/a"}}"#, "/w/a"),
            Some(SessionFacts { model: None, effort: None }),
            "a record without the fields is still that pane's record"
        );
    }

    /// The tail can begin mid-line; a half record must not be read as
    /// a whole one.
    #[test]
    fn a_truncated_leading_line_is_skipped() {
        let whole = turn("/w/a", "gpt-6-astra", "high");
        let tail = format!("ext\":\"payload\":{{\"cwd\":\"/w/a\",\"model\":\"WRONG\"\n{whole}");
        let got = facts_from_tail(&tail, "/w/a").expect("the whole record is there");
        assert_eq!(got.model.as_deref(), Some("gpt-6-astra"));
    }
}

#[cfg(test)]
mod config_tests {
    use super::read_model_and_effort;

    /// Only the top-level scalars count.  `~/.codex/config.toml` carries
    /// `[projects."…"]` tables whose keys would otherwise be read as the
    /// global model, and the badge would follow whichever project was
    /// listed last rather than what codex is actually running.
    #[test]
    fn per_project_tables_do_not_leak_into_the_globals() {
        let dir = std::env::temp_dir().join(format!("codexcfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "model = \"gpt-6-astra\"\nmodel_reasoning_effort = \"high\"\n\
             [projects.\"/x\"]\nmodel = \"WRONG\"\n",
        )
        .unwrap();
        let got = read_model_and_effort(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(got, (Some("gpt-6-astra".into()), Some("high".into())));
    }
}

#[cfg(test)]
#[path = "bound_rollout_tests.rs"]
mod bound_rollout_tests;
