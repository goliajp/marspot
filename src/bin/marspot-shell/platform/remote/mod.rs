//! The remote clients' process (`marspot-remote`), started and ended by
//! the `remote_enabled` setting.  With the setting off there is no such
//! process; with it on there is one, beside the shell's binary.
//!
//! One thread waits in kqueue with no timeout on the process's exit and
//! on a wake from the next settings pass, so it costs nothing while the
//! process runs.  A process that exits three times in ten minutes is not
//! started again until the setting changes.
//!
//! The image that replaces this one by execv finds the running process
//! by its pid file: one started from the same binary file with the same
//! settings is kept (devices stay connected across a shell update), any
//! other is ended and started again.  An update from a release before
//! marspot-remote leaves the program out; the updater fetches it and
//! calls for another pass, which starts it.
//!
//! Devices reach the studio through the relay at `remote_relay`, which
//! the process dials out to: `wss://<name>` over TLS, checked against
//! the system's roots or the certificate file `remote_relay_ca`; a
//! plain `host:port` only on this machine.  `remote_listen` also serves devices
//! directly, for tests, on loopback only: an address on any other
//! interface leaves remote access off, with a log line.

mod process;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use marspot_term::{lx_info, lx_warn};

use super::madcawl_host::process::{Kq, reap, terminate, try_reap};

/// Exits in `BRAKE_WINDOW` after which the process is left stopped.
const BRAKE: usize = 3;
const BRAKE_WINDOW: Duration = Duration::from_secs(600);

/// The running process's pid, 0 for none: its control socket connections
/// may make only what remote clients read.
static PID: AtomicI32 = AtomicI32::new(0);

pub(crate) fn is_remote(pid: i32) -> bool {
    pid > 0 && PID.load(Ordering::Acquire) == pid
}

/// What the settings ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Want {
    pub enabled: bool,
    /// The relay it dials out to: `wss://<name>[:<port>]`, or a plain
    /// `host:port` on this machine.
    pub relay: Option<String>,
    /// A PEM certificate the relay's must be, instead of the system's
    /// roots (a test relay's).
    pub relay_ca: Option<String>,
    /// Where it also waits for devices itself, for tests: `host:port`,
    /// port 0 for any.
    pub listen: Option<String>,
    /// The web pages that may connect (`remote_origins`, comma
    /// separated); none by default.
    pub origins: Vec<String>,
}

impl Want {
    pub fn parse(body: &str) -> Want {
        let mut w = Want { enabled: false, relay: None, relay_ca: None, listen: None, origins: Vec::new() };
        for line in body.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.split('#').next().unwrap_or("").trim().trim_matches('"');
            match k.trim() {
                "remote_enabled" => w.enabled = matches!(v, "true" | "on" | "1" | "yes"),
                "remote_listen" => w.listen = (!v.is_empty()).then(|| v.to_string()),
                "remote_relay" => w.relay = (!v.is_empty()).then(|| v.to_string()),
                "remote_relay_ca" => w.relay_ca = (!v.is_empty()).then(|| v.to_string()),
                "remote_origins" => w.origins = v.split(',').map(str::trim).filter(|o| !o.is_empty()).map(String::from).collect(),
                _ => {}
            }
        }
        w
    }

    /// What the running process was started with, as one word for its
    /// pid file.
    pub fn token(&self) -> String {
        let (relay, listen) = (self.relay.as_deref().unwrap_or(""), self.listen.as_deref().unwrap_or(""));
        // no `|ca` part without one, so settings without it keep the
        // token a running process was started with
        let ca = self.relay_ca.as_deref().map_or(String::new(), |c| format!("|{c}"));
        format!("{relay}|{listen}|{}{ca}", self.origins.join(",")).split_whitespace().collect()
    }
}

/// Whether `listen` names an address on this machine only.
pub(super) fn loopback(listen: &str) -> bool {
    let Some((host, _)) = listen.rsplit_once(':') else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Where the program is: beside this binary, else in the binaries tree
/// a shell update runs from, else in the app bundle.
fn program() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.parent()?.join("marspot-remote");
    let tree = marspot_term::paths::binaries_root().join("current").join("marspot-remote");
    let bundle = std::env::var_os("MARSPOT_BUNDLE_DIR").map(|d| PathBuf::from(d).join("marspot-remote"));
    [Some(beside.clone()), Some(tree), bundle].into_iter().flatten().find(|p| p.is_file()).or(Some(beside))
}

/// Where the process is started from and what it is handed.
#[derive(Clone, Debug)]
pub(super) struct Config {
    pub program: PathBuf,
    pub dir: PathBuf,
    pub control: PathBuf,
    pub log: PathBuf,
    pub want: Want,
}

impl Config {
    fn of_env(mut want: Want) -> Option<Config> {
        if want.enabled
            && let Some(l) = want.listen.as_deref().filter(|l| !loopback(l))
        {
            lx_warn!("remote.listen_refused", "remote_listen is not a loopback address; remote access stays off", listen = l);
            want.enabled = false;
        }
        let program = program()?;
        let root = marspot_term::paths::state_root();
        Some(Config {
            program,
            dir: root.join("remote"),
            control: root.join("control.sock"),
            log: marspot_term::paths::log_dir().join("marspot-remote.log"),
            want,
        })
    }

    fn pid_file(&self) -> PathBuf {
        self.dir.join("remote.pid")
    }
}

struct Running {
    wake: UnixStream,
    thread: JoinHandle<()>,
    want: Want,
    /// The program was not there when this began.
    missing: bool,
}

impl Running {
    /// Whether a pass asking for `cfg` leaves it: the settings are the
    /// same, and it is not waiting for a program that has arrived.  One
    /// that gave up stays given up until the setting changes.
    fn serves(&self, cfg: &Config) -> bool {
        self.want == cfg.want && !(self.missing && cfg.program.is_file())
    }
}

struct Supervisor {
    run: Option<Running>,
    previous_looked: bool,
}

static SUP: Mutex<Supervisor> = Mutex::new(Supervisor { run: None, previous_looked: false });

/// Read the settings and start, keep or end the process to match; off
/// the calling thread, which may be the main one.
pub(crate) fn reconcile() {
    let spawned = marspot_term::threads::Builder::new().name("remote-reconcile".into()).spawn(|| {
        let mut sup = SUP.lock().unwrap_or_else(|p| p.into_inner());
        // what an update staged is for the image it started: taken once,
        // before this one looks for its program
        if !sup.previous_looked
            && let Err(e) = marspot_term::updater::promote_pending_remote()
        {
            lx_warn!("remote.promote_failed", &e.to_string());
        }
        let body = std::fs::read_to_string(marspot::settings::path()).unwrap_or_default();
        if let Some(cfg) = Config::of_env(Want::parse(&body)) {
            sup.apply(cfg);
        }
    });
    if let Err(e) = spawned {
        lx_warn!("remote.reconcile_failed", &e.to_string());
    }
}

impl Supervisor {
    fn apply(&mut self, cfg: Config) {
        let adopted = if self.previous_looked { None } else { process::previous(&cfg) };
        self.previous_looked = true;
        if self.run.as_ref().is_some_and(|r| r.serves(&cfg)) {
            return;
        }
        self.stop();
        if !cfg.want.enabled {
            if let Some(pid) = adopted {
                end(&cfg, pid);
            }
            return;
        }
        let spawned = marspot_term::exec_lock::pair().and_then(|(wake, waker)| {
            let (want, missing) = (cfg.want.clone(), !cfg.program.is_file());
            let thread = marspot_term::threads::Builder::new().name("remote-proc".into()).spawn(move || serve(&cfg, waker, adopted))?;
            Ok(Running { wake, thread, want, missing })
        });
        match spawned {
            Ok(r) => self.run = Some(r),
            Err(e) => lx_warn!("remote.thread_failed", &e.to_string()),
        }
    }

    fn stop(&mut self) {
        if let Some(r) = self.run.take() {
            let _ = (&r.wake).write_all(&[0]);
            let _ = r.thread.join();
        }
    }
}

fn end(cfg: &Config, pid: i32) {
    PID.store(0, Ordering::Release);
    let status = terminate(pid).map_or_else(|| "unknown".to_string(), |s| s.to_string());
    let _ = std::fs::remove_file(cfg.pid_file());
    lx_info!("remote.ended", "the remote clients' process was ended", pid = pid, status = status);
}

const WAKE: usize = 1;
const CHILD: usize = 2;

/// Keep one process running until told to stop or the brake holds.
fn serve(cfg: &Config, wake: UnixStream, mut running: Option<i32>) {
    let kq = match Kq::new() {
        Ok(k) => k,
        Err(e) => return lx_warn!("remote.kqueue_failed", &e.to_string()),
    };
    if let Err(e) = kq.read(wake.as_raw_fd() as usize, libc::EV_ADD, WAKE) {
        return lx_warn!("remote.kqueue_failed", &e.to_string());
    }
    let mut exits: Vec<Instant> = Vec::new();
    loop {
        let pid = match running.take() {
            Some(p) => p,
            None => match process::spawn(cfg) {
                Ok(p) => p,
                Err(e) => return lx_warn!("remote.spawn_failed", &e.to_string(), program = cfg.program.display()),
            },
        };
        PID.store(pid, Ordering::Release);
        process::write_pid_file(cfg, pid);
        let registered = kq.exit(pid, CHILD).is_ok();
        let gone = if registered { try_reap(pid) } else { None };
        let stop = gone.is_none() && registered && !matches!(kq.wait(None), Ok(Some(CHILD)));
        if stop {
            return end(cfg, pid);
        }
        let status = gone.or_else(|| reap(pid)).map_or_else(|| "unknown".to_string(), |s| s.to_string());
        PID.store(0, Ordering::Release);
        let _ = std::fs::remove_file(cfg.pid_file());
        let now = Instant::now();
        exits.retain(|t| now.duration_since(*t) < BRAKE_WINDOW);
        exits.push(now);
        lx_warn!("remote.exited", "the remote clients' process exited", pid = pid, status = status, in_window = exits.len());
        if exits.len() >= BRAKE {
            return lx_warn!("remote.gave_up", "the remote clients' process kept exiting; not started again until the setting changes");
        }
    }
}
