//! Acceptance 4: the host runs as a launchd job.  `launchctl kickstart
//! -k` kills it and starts it again; the session process it started is
//! still running, and the new host attaches to it under the same
//! number without starting the agent again.  The job has a label of
//! its own under `jp.golia.marspot.test.`, its plist lives in the
//! sandbox and is loaded from there, and it is booted out when the test
//! ends.
//!
//! Ignored in the suite: it loads a launchd job into the user's GUI
//! domain, so it runs only through bin/test-embed-launchd.sh, which
//! holds the runner's lock and, on any exit, boots the job out, ends
//! the processes this test wrote down (`EMBED_LAUNCHD_RECORD`) and
//! checks that nothing of it is left.

mod support;

use std::ffi::CString;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use support::{Sandbox, alive};

/// A file read as it grows: an end of file waits for more.  A file
/// shorter than what was read (opened again with truncation) is read
/// from its start.
struct Follow(File);

impl Read for Follow {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.0.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            let at = self.0.stream_position()?;
            if self.0.metadata()?.len() < at {
                self.0.seek(SeekFrom::Start(0))?;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn launchctl(args: &[&str]) -> std::process::Output {
    Command::new("/bin/launchctl").args(args).output().unwrap()
}

const PREFIX: &str = "jp.golia.marspot.test.embed.";

fn domain() -> String {
    // SAFETY: getuid only reads.
    format!("gui/{}", unsafe { marspot_sys::getuid() })
}

/// One line for the script that runs this test to clean up after it.
fn record(line: &str) {
    let Some(path) = std::env::var_os("EMBED_LAUNCHD_RECORD") else { return };
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    writeln!(f, "{line}").unwrap();
}

/// Boot out the jobs of this test that a run which no longer exists
/// left loaded: the label names the test process that loaded it.
fn clean_dead_labels() {
    let out = launchctl(&["print", &domain()]);
    let text = String::from_utf8_lossy(&out.stdout);
    for label in text.split_whitespace().filter(|w| w.starts_with(PREFIX)) {
        let pid = label[PREFIX.len()..].split('-').next().and_then(|p| p.parse::<i32>().ok());
        if pid.is_some_and(|p| !alive(p)) {
            let _ = launchctl(&["bootout", &format!("{}/{label}", domain())]);
        }
    }
}

/// A loaded launchd job, booted out when dropped.
struct Job {
    target: String,
}

impl Job {
    fn load(sb: &Sandbox, stdin: &Path, stdout: &Path) -> Job {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() % 1_000_000_000;
        let label = format!("{PREFIX}{}-{n}", std::process::id());
        record(&format!("label {label}"));
        record(&format!("dir {}", sb.dir.display()));
        let args: String = sb.host_args().iter().map(|a| format!("<string>{}</string>", xml(a))).collect();
        let env: String = sb.host_env().iter().map(|(k, v)| format!("<key>{}</key><string>{}</string>", xml(k), xml(v))).collect();
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>Label</key><string>{label}</string>\
             <key>ProgramArguments</key><array>{args}</array>\
             <key>EnvironmentVariables</key><dict>{env}</dict>\
             <key>StandardInPath</key><string>{}</string>\
             <key>StandardOutPath</key><string>{}</string>\
             <key>StandardErrorPath</key><string>{}</string>\
             <key>RunAtLoad</key><true/>\
             <key>AbandonProcessGroup</key><true/>\
             </dict></plist>\n",
            xml(&stdin.to_string_lossy()),
            xml(&stdout.to_string_lossy()),
            xml(&sb.dir.join("host.err").to_string_lossy()),
        );
        let path = sb.dir.join(format!("{label}.plist"));
        std::fs::write(&path, plist).unwrap();
        let domain = domain();
        let out = launchctl(&["bootstrap", &domain, path.to_str().unwrap()]);
        assert!(out.status.success(), "bootstrap: {}", String::from_utf8_lossy(&out.stderr));
        Job { target: format!("{domain}/{label}") }
    }

    fn kickstart_kill(&self) {
        let out = launchctl(&["kickstart", "-k", &self.target]);
        assert!(out.status.success(), "kickstart: {}", String::from_utf8_lossy(&out.stderr));
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = launchctl(&["bootout", &self.target]);
    }
}

fn mkfifo(path: &Path) {
    let c = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path in the sandbox.
    assert_eq!(unsafe { marspot_sys::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", std::io::Error::last_os_error());
}

#[test]
#[ignore = "loads a launchd job; run by bin/test-embed-launchd.sh"]
fn embed_a_launchd_host_restarted_by_kickstart_finds_its_session_running() {
    clean_dead_labels();
    let sb = Sandbox::new();
    let (fifo, out) = (sb.dir.join("host.in"), sb.dir.join("host.out"));
    mkfifo(&fifo);
    File::create(&out).unwrap();
    // held open for writing as well, so the job's reads never end and
    // its opening the pipe never waits
    let input = std::fs::OpenOptions::new().read(true).write(true).open(&fifo).unwrap();
    let job = Job::load(&sb, &fifo, &out);
    let mut h = support::Host::over(None, Box::new(input), BufReader::new(Follow(File::open(&out).unwrap())));
    let first = h.pid();
    record(&format!("pid {first}"));
    let id = h.start(&sb, "w1");
    let l3 = sb.l3_pid(id);
    record(&format!("pid {l3}"));
    h.wait_state(id, "AwaitingInput", 20);
    for l in sb.logged("start") {
        record(&format!("pid {}", l.split('\t').nth(1).unwrap()));
    }

    job.kickstart_kill();
    let second = h.opened(20);
    record(&format!("pid {second}"));
    assert_ne!(second, first, "launchd started the host again");
    assert!(!alive(first), "the first host is gone");
    h.wait_line(10, |l| l.contains(&format!("SessionRestored {{ s: SessionId({id}), how: Reattached }}")));
    assert_eq!(sb.l3_pid(id), l3, "the same session process");
    assert!(alive(l3), "the session process outlived its host's job");
    assert!(h.cmd(&format!("say {id} next t1 after the restart")).starts_with("ok say"));
    h.wait_line(20, |l| l.contains("state: AwaitingInput, tag: Some(\"t1\")"));
    assert_eq!(sb.logged("start").len(), 1, "the agent was not started again");
    drop(job);
}
