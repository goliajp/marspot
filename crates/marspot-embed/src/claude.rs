//! What is particular to a hosted Claude session: its launch line, the
//! flags a host may pass, where its record and transcript are, and what
//! its transcript says it is doing.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use marspot_adapters::claude::activity::activity_of;
use marspot_agent::state::Activity;

use crate::error::{Error, Refusal};
use crate::meta::Meta;
use crate::types::{Class, Prompt, PromptId, PromptKind, State};

/// The program a launch line names.  Tests point it at a stand-in by
/// absolute path, so nothing found on a search path is ever run.
fn program() -> String {
    std::env::var("MARSPOT_TEST_AGENT_BIN").unwrap_or_else(|_| "claude".to_string())
}

/// Flags that do not touch permission and are replayed whenever the
/// agent is started again; `true`: the flag takes every word up to the
/// next flag.
fn carried(flag: &str) -> Option<bool> {
    match flag {
        "--append-system-prompt" | "--append-system-prompt-file" | "--system-prompt-file" => Some(false),
        "--add-dir" | "--mcp-config" => Some(true),
        _ => None,
    }
}

/// `args` as passed, once every flag in it is a carried one; a
/// permission flag or any other flag is refused by name.
pub(crate) fn allowed_args(args: &[String]) -> Result<Vec<String>, Error> {
    let mut i = 0;
    while i < args.len() {
        let w = &args[i];
        let name = w.split_once('=').map_or(w.as_str(), |(n, _)| n);
        let Some(many) = carried(name) else {
            return Err(Error::Refused { why: Refusal::FlagNotAllowed { flag: name.to_string() } });
        };
        i += 1;
        if !w.contains('=') {
            if i >= args.len() {
                return Err(Error::Refused { why: Refusal::FlagNotAllowed { flag: name.to_string() } });
            }
            i += 1;
            while many && i < args.len() && !args[i].starts_with('-') {
                i += 1;
            }
        }
    }
    Ok(args.to_vec())
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The line typed into the session's new shell to start the agent, or,
/// with `resume`, to start it again on the same conversation; `prompt`
/// is the agent's first message.
pub(crate) fn launch_line(m: &Meta, resume: bool, control: &Path, prompt: Option<&str>) -> String {
    let mut words = vec![
        format!("CLAUDE_CONFIG_DIR={}", quote(&m.config_dir.to_string_lossy())),
        format!("MARSPOT_CONTROL={}", quote(&control.to_string_lossy())),
        quote(&program()),
        if resume { "--resume" } else { "--session-id" }.to_string(),
        quote(&m.conversation),
    ];
    if let Some(model) = &m.model {
        words.extend(["--model".to_string(), quote(model)]);
    }
    match m.class {
        Class::Bypass => words.push("--dangerously-skip-permissions".into()),
        Class::Prompting => words.extend(["--permission-mode".to_string(), "default".to_string()]),
    }
    words.extend(m.args.iter().map(|a| quote(a)));
    if let Some(p) = prompt {
        words.extend(["--".to_string(), quote(p)]);
    }
    let mut line = words.join(" ");
    line.push('\r');
    line
}

/// Claude names a project directory after its working directory, every
/// character but a letter or digit made `-`.
fn project_dir(config: &Path, cwd: &Path) -> PathBuf {
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let slug: String = cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    config.join("projects").join(slug)
}

pub(crate) fn transcript(m: &Meta) -> PathBuf {
    project_dir(&m.config_dir, &m.cwd).join(format!("{}.jsonl", m.conversation))
}

/// The directories whose changes can change what the session is doing
/// until it has a transcript and a record: its project directory (the
/// transcript appears there) and the session registry (the agent's
/// record appears there).  Made if missing, so they can be watched from
/// the start.  Every session of the account writes the registry, and
/// every session in the same directory the project directory, so they
/// are watched only until both are found ([`settled`]); after that the
/// transcript alone says what the agent does.
pub(crate) fn watched_dirs(m: &Meta) -> Vec<PathBuf> {
    let dirs = vec![project_dir(&m.config_dir, &m.cwd), registry_dir(m)];
    for d in &dirs {
        let _ = std::fs::create_dir_all(d);
    }
    dirs
}

/// Whether the session's transcript and its agent's record are both
/// there, so its shared directories need no watching.
pub(crate) fn settled(m: &Meta) -> bool {
    transcript(m).exists() && record(m).is_some()
}

pub(crate) fn registry_dir(m: &Meta) -> PathBuf {
    m.config_dir.join("sessions")
}

/// The live registry record of the session's agent.
pub(crate) fn record(m: &Meta) -> Option<marspot_peer::registry::Entry> {
    marspot_peer::registry::list_live(&registry_dir(m))
        .into_iter()
        .find(|e| e.session_id.as_deref() == Some(m.conversation.as_str()))
}

fn tail(path: &Path) -> Option<String> {
    const WINDOW: u64 = 64 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(WINDOW))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Whether the agent has a process younger than the transcript's last
/// write: a tool running, rather than an approval waited on.
fn young_child(agent_pid: i32, transcript: &Path) -> bool {
    let Some(written) = std::fs::metadata(transcript).ok().and_then(|m| m.modified().ok()) else { return false };
    let written = written.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let table = marspot_proc::ProcTable::take();
    marspot_adapters::claude::activity::young_child(written, table.descendants(agent_pid).iter().map(|r| r.start_unix))
}

/// What the session's agent is doing now, read off its transcript; a
/// session with no transcript yet waits for input once its agent is
/// registered.  `prompt` numbers a new approval.
pub(crate) fn state(m: &Meta, prompt: &mut u64) -> State {
    let path = transcript(m);
    let rec = record(m);
    let Some(text) = tail(&path) else {
        return if rec.is_some() { State::AwaitingInput } else { State::Busy };
    };
    let first = activity_of(Some(&text), false);
    let activity = match (first, &rec) {
        (Activity::ToolPending { .. }, Some(r)) => activity_of(Some(&text), young_child(r.pid, &path)),
        (a, _) => a,
    };
    match activity {
        Activity::AwaitingUser => State::AwaitingInput,
        Activity::ToolPending { executing: false } => {
            *prompt += 1;
            State::AwaitingApproval(Prompt { id: PromptId(*prompt), kind: PromptKind::Other, detail: String::new(), options: Vec::new() })
        }
        _ => State::Busy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn only_carried_flags_pass_and_permission_flags_are_named() {
        assert!(allowed_args(&v(&["--add-dir", "/a", "/b", "--append-system-prompt-file=/p"])).is_ok());
        for bad in ["--permission-mode", "--dangerously-skip-permissions", "--verbose"] {
            match allowed_args(&v(&[bad, "x"])) {
                Err(Error::Refused { why: Refusal::FlagNotAllowed { flag } }) => assert_eq!(flag, bad),
                other => panic!("{other:?}"),
            }
        }
        assert!(allowed_args(&v(&["--add-dir"])).is_err(), "a carried flag needs its value");
    }

    #[test]
    fn a_project_directory_is_named_as_claude_names_it() {
        let d = project_dir(Path::new("/c"), Path::new("/no/such/dir.x_y"));
        assert_eq!(d, Path::new("/c/projects/-no-such-dir-x-y"));
    }
}
