//! Starting the remote clients' process, and the pid file that lets the
//! image replacing this one by execv find it again.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use marspot_term::{lx_info, lx_warn};

use super::Config;
use super::super::madcawl_host::process::terminate;
use marspot_term::spawn_gate::Gated;

/// Its own log is cut back to nothing at a start past this.
const LOG_CAP: u64 = 1 << 20;

/// What tells one build of the program from another: the file's inode
/// and modification time (an install replaces it by rename).
fn program_stamp(p: &Path) -> Option<(u64, i64)> {
    fs::metadata(p).ok().map(|m| (m.ino(), m.mtime()))
}

pub(super) fn spawn(cfg: &Config) -> io::Result<i32> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&cfg.dir)?;
    if let Some(d) = cfg.log.parent() {
        fs::create_dir_all(d)?;
    }
    let log = fs::OpenOptions::new().create(true).append(true).open(&cfg.log)?;
    if log.metadata()?.len() > LOG_CAP {
        log.set_len(0)?;
    }
    let mut cmd = Command::new(&cfg.program);
    cmd.arg("--dir")
        .arg(&cfg.dir)
        .arg("--control")
        .arg(&cfg.control)
        .args(cfg.want.relay.iter().flat_map(|r| ["--relay", r.as_str()]))
        .args(cfg.want.relay_ca.iter().flat_map(|c| ["--relay-ca", c.as_str()]))
        .args(cfg.want.listen.iter().flat_map(|l| ["--listen", l.as_str()]))
        .args(cfg.want.origins.iter().flat_map(|o| ["--origin", o.as_str()]))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    let limit = marspot_term::inherited_fds::close_limit();
    // SAFETY: close_inherited makes close calls only, async-signal-safe;
    // descriptors another thread holds without close-on-exec for a
    // moment must not live on in the child
    unsafe {
        cmd.pre_exec(move || {
            marspot_term::inherited_fds::close_inherited(limit, &[]);
            Ok(())
        });
    }
    let pid = cmd.gated_spawn()?.id() as i32;
    lx_info!("remote.started", "the remote clients' process started", pid = pid, relay = cfg.want.relay.as_deref().unwrap_or(""), listen = cfg.want.listen.as_deref().unwrap_or(""));
    Ok(pid)
}

pub(super) fn write_pid_file(cfg: &Config, pid: i32) {
    let start = marspot_proc::proc_row(pid).map_or(0, |r| r.start_us);
    let (ino, mtime) = program_stamp(&cfg.program).unwrap_or((0, 0));
    if let Err(e) = fs::write(cfg.pid_file(), format!("{pid} {start} {ino} {mtime} {}\n", cfg.want.token())) {
        lx_warn!("remote.pid_file_failed", &e.to_string());
    }
}

/// A pid file's pid, start time, program inode and mtime, and the
/// settings token (empty when an older image wrote none).
pub(super) fn parse_pid_file(text: &str) -> Option<(i64, i64, i64, i64, String)> {
    let mut w = text.split_whitespace();
    let mut n = || w.next()?.parse::<i64>().ok();
    let (pid, start, ino, mtime) = (n()?, n()?, n()?, n()?);
    Some((pid, start, ino, mtime, w.next().unwrap_or("").to_string()))
}

/// The process a previous image of this one started, if it is still our
/// child: kept when it runs the binary there is now with the settings
/// asked for now, else ended.
pub(super) fn previous(cfg: &Config) -> Option<i32> {
    let text = fs::read_to_string(cfg.pid_file()).ok()?;
    let (pid, start, ino, mtime, token) = parse_pid_file(&text)?;
    // a pid of 0 or below would name a whole group
    let pid = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    // an inherited child: from here on this module alone waits for it
    if crate::inherited::disown(pid) {
        return None;
    }
    let mut st = 0;
    // SAFETY: a non-blocking look at one pid; ECHILD when it is not ours
    let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
    if r != 0 || marspot_proc::proc_row(pid).map(|p| p.start_us as i64) != Some(start) {
        return None;
    }
    if program_stamp(&cfg.program) == Some((ino as u64, mtime)) && cfg.want.enabled && token == cfg.want.token() {
        lx_info!("remote.kept", "the previous image's remote process runs this build; kept", pid = pid);
        return Some(pid);
    }
    let status = terminate(pid).map_or_else(|| "unknown".to_string(), |s| s.to_string());
    lx_info!("remote.previous_ended", "ended the previous image's remote process", pid = pid, status = status);
    None
}
