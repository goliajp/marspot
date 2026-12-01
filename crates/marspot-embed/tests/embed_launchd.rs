//! Acceptance 4: the host runs as a launchd job.  `launchctl kickstart
//! -k` kills it and starts it again; the session process it started is
//! still running, and the new host attaches to it under the same
//! number without starting the agent again.  The job has a label of
//! its own, lives in the sandbox and is booted out when the test ends.

mod support;

use std::ffi::CString;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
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

/// A loaded launchd job, booted out when dropped.
struct Job {
    target: String,
}

impl Job {
    fn load(sb: &Sandbox, stdin: &Path, stdout: &Path) -> Job {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() % 1_000_000_000;
        let label = format!("jp.golia.marspot.test.embed.{}-{n}", std::process::id());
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
        // SAFETY: getuid only reads.
        let domain = format!("gui/{}", unsafe { marspot_sys::getuid() });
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
fn embed_a_launchd_host_restarted_by_kickstart_finds_its_session_running() {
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
    let id = h.start(&sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    let l3 = sb.l3_pid(id);

    job.kickstart_kill();
    let second = h.opened(20);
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
