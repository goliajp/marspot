//! Looking a path up in the table.

use super::Kind::External;
use super::{pattern, Entry, LEFT_BEHIND, STATE_MAP};

/// The row of the file at `path`, relative to the state root.
pub(crate) fn lookup(path: &str) -> Option<&'static Entry> {
    STATE_MAP.iter().find(|e| pattern::matches(e.path, path))
}

/// Whether some row puts files under the directory `dir`.  The rows
/// that match at any depth are left out: they would vouch for every
/// directory.
pub(crate) fn has_dir(dir: &str) -> bool {
    STATE_MAP.iter().filter(|e| !e.path.starts_with("**")).any(|e| pattern::is_dir_of(e.path, dir))
}

/// Whether `path` names a registered file or a directory files are
/// registered under.
pub(crate) fn is_registered(path: &str) -> bool {
    lookup(path).is_some_and(|e| !e.path.starts_with("**")) || has_dir(path)
}

/// The rows a path today's source builds may fall under.  Not the
/// catch-alls, which would vouch for anything; not what only older
/// builds left; not a whole tree that belongs to another program (a
/// helper agent's home): a path marspot builds there is a file marspot
/// uses and needs a row of its own.
pub(crate) fn source_rows() -> impl Iterator<Item = &'static Entry> {
    STATE_MAP.iter().filter(|e| !e.path.starts_with("**") && e.writer != LEFT_BEHIND && !(e.kind == External && e.path.ends_with("/**")))
}

/// Whether today's code may write the file `path`: some row of
/// [`source_rows`] is its row.
pub(crate) fn source_may_write(path: &str) -> bool {
    source_rows().any(|e| pattern::matches(e.path, path))
}

/// Whether today's code may put files under the directory `dir`.
pub(crate) fn source_may_write_under(dir: &str) -> bool {
    source_rows().any(|e| pattern::is_dir_of(e.path, dir))
}

/// The fact rows rotated by a rename, and the rows of the files their
/// bytes move to (`.gz` ones compressed).  The run audit lets such a
/// file restart only when its earlier bytes now begin one of those; the
/// rotated files themselves are only renamed over, aged out or, for
/// `zombie/dryrun.log.1`, replaced.
pub(crate) const ROTATED: &[(&str, &[&str])] = &[
    ("control-audit.log", &["control-audit.log.<n>"]),
    ("helpers/events.log", &["helpers/events.log.<n>"]),
    ("zombie/dryrun.log", &["zombie/dryrun.log.1"]),
    ("logs/marspot.log", &["logs/marspot.<n>.log", "logs/marspot.<n>.log.gz"]),
];
