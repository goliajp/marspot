//! Another process's argv and environment, via `sysctl(KERN_PROCARGS2)`.

use std::cell::RefCell;
use std::sync::OnceLock;

/// `kern.argmax`, read once: the largest argv + envp block the kernel
/// will hand out, so one buffer of this size fits every process.
fn argmax() -> Option<usize> {
    static ARGMAX: OnceLock<Option<usize>> = OnceLock::new();
    *ARGMAX.get_or_init(|| {
        let mut v: marspot_sys::c_int = 0;
        let mut sz: marspot_sys::size_t = std::mem::size_of::<marspot_sys::c_int>();
        let mut mib = [marspot_sys::CTL_KERN, marspot_sys::KERN_ARGMAX];
        let r = unsafe {
            marspot_sys::sysctl(
                mib.as_mut_ptr(),
                2,
                &mut v as *mut _ as *mut marspot_sys::c_void,
                &mut sz,
                std::ptr::null_mut(),
                0,
            )
        };
        (r == 0 && v > 0).then_some(v as usize)
    })
}

/// Room for the largest block the kernel hands out, mapped rather than
/// allocated: the kernel takes the block from the end of whatever room
/// it is given, so the room has to be `kern.argmax` (a megabyte), while
/// a block is a few kilobytes.  Pages of a mapping that were never
/// written cost nothing; the same megabyte from the allocator is
/// written once to zero it and stays the process's for good.
struct Room {
    at: *mut u8,
    len: usize,
}

impl Room {
    fn map(len: usize) -> Option<Room> {
        // SAFETY: an anonymous private mapping of `len` bytes, or MAP_FAILED.
        let at = unsafe {
            marspot_sys::mmap(std::ptr::null_mut(), len, marspot_sys::PROT_READ | marspot_sys::PROT_WRITE, marspot_sys::MAP_ANON | marspot_sys::MAP_PRIVATE, -1, 0)
        };
        (at != marspot_sys::MAP_FAILED).then_some(Room { at: at.cast(), len })
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map`, unmapped once.
        unsafe { marspot_sys::munmap(self.at.cast(), self.len) };
    }
}

thread_local! {
    static ROOM: RefCell<Option<Room>> = const { RefCell::new(None) };
}

/// Give back the calling thread's room.  For a thread that asked once
/// and stays for days with nothing more to ask.
pub fn release_room() {
    ROOM.with(|cell| cell.borrow_mut().take());
}

/// Run `f` over `pid`'s raw `KERN_PROCARGS2` block, in a per-thread
/// room that is mapped once and reused.
fn with_procargs<T>(pid: i32, f: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    const KERN_PROCARGS2: marspot_sys::c_int = 49;
    let cap = argmax()?;
    ROOM.with(|cell| {
        let mut room = cell.borrow_mut();
        if room.is_none() {
            *room = Some(Room::map(cap)?);
        }
        let room = room.as_ref()?;
        let mut mib = [marspot_sys::CTL_KERN, KERN_PROCARGS2, pid];
        let mut got: marspot_sys::size_t = room.len;
        // SAFETY: the kernel writes at most `got` bytes into the room.
        let r = unsafe {
            marspot_sys::sysctl(mib.as_mut_ptr(), 3, room.at.cast(), &mut got, std::ptr::null_mut(), 0)
        };
        if r != 0 {
            return None;
        }
        // SAFETY: `got` bytes of the room were just written; the rest of
        // a fresh mapping reads as zero.  Nothing else holds the room
        // while the cell is borrowed.
        f(unsafe { std::slice::from_raw_parts(room.at, got.min(room.len)) })
    })
}

/// Split a `KERN_PROCARGS2` block into argv and the bytes after it.
///
/// Layout: `[argc: i32][exec path]\0[padding \0s][argv[0]]\0...[argv[argc-1]]\0[envp...]`.
/// An empty argv element is kept.  An empty argv[0] cannot be told
/// from the padding and is lost; nothing we look for runs with one.
fn split_argv(block: &[u8]) -> Option<(Vec<&[u8]>, &[u8])> {
    let argc = i32::from_ne_bytes(block.get(..4)?.try_into().ok()?);
    let argc = usize::try_from(argc).ok()?;
    let mut rest = &block[4..];
    let path_end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    rest = &rest[path_end..];
    let first = rest.iter().position(|&b| b != 0).unwrap_or(rest.len());
    rest = &rest[first..];
    let mut argv = Vec::with_capacity(argc.min(256));
    for _ in 0..argc {
        if rest.is_empty() {
            break;
        }
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        argv.push(&rest[..end]);
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    Some((argv, rest))
}

/// The value of `key` in an envp area: NUL-separated `KEY=VALUE`
/// entries ending at an empty entry.
///
/// NULs before the first entry are skipped.  A process that writes a
/// shorter title over its argv leaves argc as it was, so the elements
/// counted off are fewer bytes than the area held and its zeroed tail
/// is still in front of the environment.
fn env_lookup<'a>(env: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let key = key.as_bytes();
    let mut env = &env[env.iter().position(|&b| b != 0).unwrap_or(env.len())..];
    while !env.is_empty() {
        let end = env.iter().position(|&b| b == 0).unwrap_or(env.len());
        let entry = &env[..end];
        if entry.is_empty() {
            return None;
        }
        if entry.len() > key.len() && entry.starts_with(key) && entry[key.len()] == b'=' {
            return Some(&entry[key.len() + 1..]);
        }
        env = env.get(end + 1..).unwrap_or(&[]);
    }
    None
}

/// `pid`'s argv, one string per element, empty elements included.
pub fn proc_argv(pid: i32) -> Option<Vec<String>> {
    with_procargs(pid, |block| {
        let (argv, _) = split_argv(block)?;
        Some(
            argv.iter()
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect(),
        )
    })
}

/// Full command line of `pid`: argv joined by spaces.  Empty argv gives
/// an empty string.
pub fn proc_cmdline(pid: i32) -> Option<String> {
    with_procargs(pid, |block| {
        let (argv, _) = split_argv(block)?;
        let mut out = String::new();
        for (i, a) in argv.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(&String::from_utf8_lossy(a));
        }
        Some(out)
    })
}

/// Look up one environment variable on a running pid.  None when the
/// variable is not set or the call is denied (sandbox / SIP).
pub fn proc_env_value(pid: i32, key: &str) -> Option<String> {
    with_procargs(pid, |block| {
        let (_, env) = split_argv(block)?;
        env_lookup(env, key).map(|v| String::from_utf8_lossy(v).into_owned())
    })
}

/// Several environment variables of `pid` from one read, in the order
/// of `keys`.  None when the call is denied or the pid is gone.
pub fn proc_env_values(pid: i32, keys: &[&str]) -> Option<Vec<Option<String>>> {
    with_procargs(pid, |block| {
        let (_, env) = split_argv(block)?;
        Some(keys.iter().map(|k| env_lookup(env, k).map(|v| String::from_utf8_lossy(v).into_owned())).collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn footprint() -> u64 {
        // SAFETY: the kernel fills the struct or fails; all-zero is valid.
        unsafe {
            let mut info: marspot_sys::rusage_info_v4 = std::mem::zeroed();
            marspot_sys::proc_pid_rusage(marspot_sys::getpid(), marspot_sys::RUSAGE_INFO_V4, (&raw mut info).cast());
            info.ri_phys_footprint
        }
    }

    /// The room is a megabyte and a block a few kilobytes: asking must
    /// cost the process the block, not the room.  Asked on a thread of
    /// its own, whose room is new.
    #[test]
    fn asking_costs_the_pages_written_and_not_the_whole_room() {
        let pid = std::process::id() as i32;
        std::thread::spawn(move || {
            let before = footprint();
            let argv = proc_argv(pid).expect("our own argv");
            assert!(!argv.is_empty());
            let grew = footprint().saturating_sub(before);
            assert!(grew < 512 * 1024, "reading one argv grew the footprint by {grew} bytes");
            release_room();
            assert_eq!(proc_argv(pid), Some(argv), "a released room is mapped again when asked");
        })
        .join()
        .expect("the asking thread");
    }

    fn block(argc: i32, body: &[u8]) -> Vec<u8> {
        let mut v = argc.to_ne_bytes().to_vec();
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn split_keeps_empty_elements_and_finds_the_environment() {
        let b = block(4, b"/bin/sh\0\0\0\0sh\0-c\0\0x\0A=1\0KEY=v\0\0junk");
        let (argv, env) = split_argv(&b).expect("parse");
        assert_eq!(argv, vec![&b"sh"[..], b"-c", b"", b"x"]);
        assert_eq!(env_lookup(env, "KEY"), Some(&b"v"[..]));
        assert_eq!(env_lookup(env, "KE"), None);
        assert_eq!(
            env_lookup(env, "junk"),
            None,
            "lookup stops at the empty entry"
        );
    }

    #[test]
    fn split_stays_in_bounds_on_truncated_blocks() {
        assert!(split_argv(&[1, 0]).is_none());
        let b = block(5, b"/bin/sh\0\0sh\0-c");
        let (argv, env) = split_argv(&b).expect("parse");
        assert_eq!(argv, vec![&b"sh"[..], b"-c"]);
        assert!(env.is_empty());
        assert!(split_argv(&block(-1, b"x\0")).is_none());
        let empty = block(3, b"");
        assert!(split_argv(&empty).expect("parse").0.is_empty());
    }

    /// A process that retitles itself: started as `kimi --yolo --model
    /// some-model-name`, it wrote `kimi-code` over its argv area and
    /// zeroed the rest, 36 bytes in all.  argc still says 4, so what
    /// follows the fourth element is a run of NULs and only then the
    /// environment.  The layout is the one a 2.5.3 build showed.
    #[test]
    fn the_environment_of_a_process_that_zeroed_its_argv_is_still_read() {
        let mut body = b"/Users/x/.kimi-code/bin/kimi\0".to_vec();
        body.extend_from_slice(b"kimi-code\0");
        body.extend_from_slice(&[0; 26]);
        body.extend_from_slice(b"HOME=/Users/x\0PATH=/usr/bin:/bin\0KIMI_CODE_HOME=/Users/x/.kimi-code-profile-2\0ZZ_LAST=tail\0");
        body.extend_from_slice(&[0; 100]);
        body.extend_from_slice(b"ptr_munge=\0");
        let b = block(4, &body);
        let (argv, env) = split_argv(&b).expect("parse");
        assert_eq!(argv, vec![&b"kimi-code"[..], b"", b"", b""]);
        assert_eq!(env_lookup(env, "KIMI_CODE_HOME"), Some(&b"/Users/x/.kimi-code-profile-2"[..]));
        assert_eq!(env_lookup(env, "ZZ_LAST"), Some(&b"tail"[..]));
        assert_eq!(env_lookup(env, "ptr_munge"), None, "what follows the environment is not part of it");
    }

    /// Read back the argv of a real process that was started with an
    /// empty element in the middle.
    #[test]
    fn a_real_argv_with_an_empty_element_round_trips() {
        use std::os::unix::process::CommandExt;
        // `; :` keeps sh from exec'ing sleep in its own place, so the
        // sleep is a child of the shell and only the group takes it
        let child = marspot_term::test_env::ChildGuard::group(
            std::process::Command::new("/bin/sh")
                .args(["-c", "sleep 30; :", "", "x"])
                .process_group(0)
                .spawn()
                .expect("spawn sh"),
        );
        let pid = child.id() as i32;
        let want = vec!["/bin/sh", "-c", "sleep 30; :", "", "x"];
        let deadline = Instant::now() + Duration::from_secs(5);
        // Both reads are retried: the arguments of a process that is in
        // the middle of forking can briefly not be read, and a single
        // read then fails the test now and then for no fault here.
        let (mut got, mut cmdline) = (None, None);
        while Instant::now() < deadline {
            got = proc_argv(pid);
            cmdline = proc_cmdline(pid);
            if got.as_deref().is_some_and(|a| a.len() == want.len()) && cmdline.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // Wait for the sleep, so the guard always has a grandchild to
        // take: dropped before the shell forks, the test passes
        // whether or not the guard kills the group.
        let mut sleeps = Vec::new();
        while sleeps.is_empty() && Instant::now() < deadline {
            sleeps = crate::child_pids(pid);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(child);
        assert_eq!(sleeps.len(), 1, "the shell started its sleep");
        let gone = Instant::now() + Duration::from_secs(2);
        while unsafe { marspot_sys::kill(sleeps[0], 0) } == 0 && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_ne!(unsafe { marspot_sys::kill(sleeps[0], 0) }, 0, "the shell's sleep outlived the test");
        assert_eq!(got.expect("argv of the child"), want);
        assert_eq!(cmdline.as_deref(), Some("/bin/sh -c sleep 30; :  x"));
    }

    #[test]
    fn one_buffer_serves_repeated_reads() {
        let me = std::process::id() as i32;
        let a = proc_cmdline(me).expect("own cmdline");
        let b = proc_cmdline(me).expect("own cmdline");
        assert_eq!(a, b);
        let cap = ROOM.with(|c| c.borrow().as_ref().map(|r| r.len));
        assert_eq!(cap, argmax(), "the room is sized from kern.argmax");
        assert!(proc_argv(i32::MAX).is_none());
    }
}
