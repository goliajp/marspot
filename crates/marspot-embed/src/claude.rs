//! What is particular to a hosted Claude session: its launch line,
//! where its record and transcript are, and what its transcript says it
//! is doing.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use marspot_adapters::claude::activity::activity_of;
use marspot_agent::state::Activity;

use crate::meta::Meta;
use crate::types::{Class, Prompt, PromptId, PromptKind, State};

/// The program a launch line names.  Tests point it at a stand-in by
/// absolute path, so nothing found on a search path is ever run.
fn program() -> String {
    std::env::var("MARSPOT_TEST_AGENT_BIN").unwrap_or_else(|_| "claude".to_string())
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The line typed into the session's new shell to start the agent, or,
/// with `resume`, to start it again on the same conversation; `prompt`
/// is the agent's first message.  `control`: the socket the agent is
/// told in `MARSPOT_CONTROL`; `None`: the variable says control is
/// disabled, so `marspot-peer` refuses rather than fall back to the
/// app's socket as it does when the variable is unset.  `args`: from
/// [`crate::launch_args::launch_args`].  The class flag comes last of
/// marspot's own and is never taken from the host's flags or files.
pub(crate) fn launch_line(m: &Meta, resume: bool, control: Option<&Path>, args: &[String], prompt: Option<&str>) -> String {
    let control = control.map_or_else(|| marspot_peer::control::CONTROL_DISABLED.into(), |c| c.to_string_lossy());
    let mut words = vec![format!("MARSPOT_CONTROL={}", quote(&control))];
    words.extend([
        format!("CLAUDE_CONFIG_DIR={}", quote(&m.config_dir.to_string_lossy())),
        quote(&program()),
        if resume { "--resume" } else { "--session-id" }.to_string(),
        quote(&m.conversation),
    ]);
    if let Some(model) = &m.model {
        words.extend(["--model".to_string(), quote(model)]);
    }
    match m.class {
        Class::Bypass => words.push("--dangerously-skip-permissions".into()),
        Class::Prompting => words.extend(["--permission-mode".to_string(), "default".to_string()]),
    }
    words.extend(args.iter().map(|a| quote(a)));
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

/// The transcript's length now; 0 before it is written.
pub(crate) fn transcript_len(m: &Meta) -> u64 {
    std::fs::metadata(transcript(m)).map_or(0, |md| md.len())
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
/// registered.  `prompt` numbers a new approval.  The flag says whether
/// the agent has come up at all: registered, or a transcript written.
/// A helper starts on its task, so it never waits for input before its
/// transcript is there: until then it has not come up.
pub(crate) fn state(m: &Meta, prompt: &mut u64) -> (State, bool) {
    let path = transcript(m);
    let rec = record(m);
    let Some(text) = tail(&path) else {
        let up = rec.is_some() && m.helper.is_none();
        return if up { (State::AwaitingInput, true) } else { (State::Busy, false) };
    };
    let first = activity_of(Some(&text), false);
    let activity = match (first, &rec) {
        (Activity::ToolPending { .. }, Some(r)) => activity_of(Some(&text), young_child(r.pid, &path)),
        (a, _) => a,
    };
    let state = match activity {
        Activity::AwaitingUser => State::AwaitingInput,
        Activity::ToolPending { executing: false } => {
            *prompt += 1;
            State::AwaitingApproval(Prompt { id: PromptId(*prompt), kind: PromptKind::Other, detail: String::new(), options: Vec::new() })
        }
        _ => State::Busy,
    };
    (state, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(class: Class) -> Meta {
        Meta {
            id: crate::types::SessionId(3),
            name: crate::types::SessionName::new("w1").unwrap(),
            agent: crate::types::Agent::Claude,
            model: None,
            profile: None,
            named_account: false,
            config_dir: "/tmp/c".into(),
            cwd: "/tmp".into(),
            args: vec!["--setting-sources".into(), "".into()],
            class,
            resident: false,
            conversation: "u".into(),
            started_at: std::time::UNIX_EPOCH,
            helper: None,
            reach: Default::default(),
        }
    }

    /// The class flag is always on the line, whatever the host's flags
    /// leave out of the settings claude reads: it never comes from them.
    #[test]
    fn the_class_is_stated_on_every_line_and_control_none_disables_the_variable() {
        let args = vec!["--setting-sources".to_string(), String::new(), "--settings".into(), "/r/s.json".into()];
        let line = launch_line(&meta(Class::Prompting), false, Some(Path::new("/r/control.sock")), &args, None);
        assert!(line.starts_with("MARSPOT_CONTROL='/r/control.sock' CLAUDE_CONFIG_DIR='/tmp/c' "), "{line}");
        assert!(line.contains(" --permission-mode default '--setting-sources' '' '--settings' '/r/s.json'\r"), "{line}");
        let line = launch_line(&meta(Class::Bypass), true, None, &args, Some("go"));
        assert!(line.starts_with("MARSPOT_CONTROL='disabled' CLAUDE_CONFIG_DIR='/tmp/c' "), "{line}");
        assert!(line.contains(" --dangerously-skip-permissions '--setting-sources'"), "{line}");
        assert!(line.ends_with(" -- 'go'\r"), "{line}");
    }

    #[test]
    fn a_project_directory_is_named_as_claude_names_it() {
        let d = project_dir(Path::new("/c"), Path::new("/no/such/dir.x_y"));
        assert_eq!(d, Path::new("/c/projects/-no-such-dir-x-y"));
    }
}
