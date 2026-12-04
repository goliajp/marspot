//! The open descriptors of another process, each named by what it is,
//! from `proc_pidinfo(PROC_PIDLISTFDS)` and `proc_pidfdinfo`.
//!
//! The structs `proc_pidfdinfo` fills are read as bytes at the offsets
//! of `<sys/proc_info.h>` (arm64 and x86_64 alike): only a few fields
//! are wanted, and the socket struct is a deep union.

use std::time::{Duration, Instant};

const PROC_PIDLISTFDS: i32 = 1;

const PROC_PIDFDVNODEPATHINFO: i32 = 2;
const PROC_PIDFDSOCKETINFO: i32 = 3;
const PROC_PIDFDPSHMINFO: i32 = 5;
const PROC_PIDFDPIPEINFO: i32 = 6;

/// `sizeof(struct vnode_fdinfowithpath)`, and where `vip_path` is in it.
const VNODE_SIZE: usize = 1200;
const VNODE_PATH: usize = 176;
/// `sizeof(struct socket_fdinfo)` and its fields: `soi_so`, `soi_type`,
/// `soi_family`, `soi_state`, `soi_kind`, and for a unix socket
/// `unsi_conn_so` and the `sun_path` of `unsi_addr` and `unsi_caddr`.
const SOCKET_SIZE: usize = 792;
const SOCKET_SO: usize = 160;
const SOCKET_TYPE: usize = 176;
const SOCKET_FAMILY: usize = 184;
const SOCKET_STATE: usize = 192;
const SOCKET_KIND: usize = 256;
const SOCKINFO_UN: i32 = 3;
const UN_CONN_SO: usize = 264;
const UN_ADDR_PATH: usize = 280 + 2;
const UN_CADDR_PATH: usize = 535 + 2;
/// `sizeof(struct pipe_fdinfo)`, `pipe_handle`, `pipe_peerhandle`.
const PIPE_SIZE: usize = 184;
const PIPE_HANDLE: usize = 160;
const PIPE_PEER: usize = 168;
/// `sizeof(struct pshm_fdinfo)` and `pshm_name`.
const PSHM_SIZE: usize = 1192;
const PSHM_NAME: usize = 168;

/// The descriptors one process held at one moment, by number.
#[derive(Clone, Debug, Default)]
pub(crate) struct FdTable(pub(crate) Vec<(i32, String)>);

impl FdTable {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// What `self` has and `other` has not, matched by what each
    /// descriptor is and not by its number or the kernel's addresses:
    /// an image makes its socket pairs again at other numbers.
    pub(crate) fn missing_from(&self, other: &FdTable) -> FdTable {
        let mut theirs: Vec<String> = other.0.iter().map(|(_, what)| shape(what)).collect();
        let mine = self.0.iter().filter(|(_, what)| {
            let s = shape(what);
            match theirs.iter().position(|t| *t == s) {
                Some(i) => {
                    theirs.swap_remove(i);
                    false
                }
                None => true,
            }
        });
        FdTable(mine.cloned().collect())
    }

    /// What each of `self` (earlier) and `later` has alone, then both
    /// tables whole, for a failure message.
    pub(crate) fn against(&self, later: &FdTable) -> String {
        format!(
            "earlier only:\n{}later only:\n{}\nearlier:\n{}later:\n{}",
            self.missing_from(later).listing(),
            later.missing_from(self).listing(),
            self.listing(),
            later.listing()
        )
    }

    /// One line per descriptor, for a failure message.
    pub(crate) fn listing(&self) -> String {
        self.0.iter().map(|(fd, what)| format!("  {fd:>4} {what}\n")).collect()
    }
}

/// The descriptors `pid` holds now.  Panics when the process cannot be
/// listed: a count of nothing must not pass as a count.
pub(crate) fn fd_table(pid: u32) -> FdTable {
    // one 8-byte `proc_fdinfo` (fd, type) per open descriptor
    let mut buf = vec![0u8; 8 * 4096];
    // SAFETY: `buf` has `buf.len()` writable bytes
    let n = unsafe { libc::proc_pidinfo(pid as i32, PROC_PIDLISTFDS, 0, buf.as_mut_ptr().cast(), buf.len() as i32) };
    assert!(n > 0, "list the fds of {pid}");
    assert!((n as usize) < buf.len(), "the fds of {pid} may not all fit in {} slots", buf.len() / 8);
    let rows = buf[..n as usize]
        .chunks_exact(8)
        .map(|c| {
            let fd = i32::from_ne_bytes(c[..4].try_into().unwrap());
            let kind = u32::from_ne_bytes(c[4..].try_into().unwrap()) as i32;
            (fd, describe(pid as i32, fd, kind))
        })
        .collect();
    FdTable(rows)
}

/// The table `pid` showed with the fewest descriptors over 300 ms: one
/// opened for a moment (a log write, a file read at boot) is gone by
/// then, one that leaked is not.
pub(crate) fn settled_fd_table(pid: u32) -> FdTable {
    let deadline = Instant::now() + Duration::from_millis(300);
    let mut fewest: Option<FdTable> = None;
    while Instant::now() < deadline {
        let t = fd_table(pid);
        if fewest.as_ref().is_none_or(|f| t.len() < f.len()) {
            fewest = Some(t);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    fewest.expect("at least one sample in 300 ms")
}

/// `what` with the kernel addresses (`so=`, `peer=`, `handle=`) blanked.
fn shape(what: &str) -> String {
    let blank = |w: &str| match w.split_once('=') {
        Some((k @ ("so" | "peer" | "handle"), _)) => format!("{k}=_"),
        _ => w.to_string(),
    };
    what.split(' ').map(blank).collect::<Vec<_>>().join(" ")
}

/// The `size`-byte struct `proc_pidfdinfo` fills for `fd`, or what to
/// list in its place: a descriptor closed meanwhile answers nothing, a
/// short answer is a struct this file has the size of wrong.
fn info(pid: i32, fd: i32, flavor: i32, size: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; size];
    // SAFETY: `b` has `size` writable bytes
    let n = unsafe { libc::proc_pidfdinfo(pid, fd, flavor, b.as_mut_ptr().cast(), size as i32) };
    match n {
        n if n as usize == size => Ok(b),
        n if n <= 0 => Err(format!("(no answer, closed while listed? {})", std::io::Error::last_os_error())),
        n => Err(format!("(proc_pidfdinfo flavor {flavor} gave {n} bytes, expected {size})")),
    }
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_ne_bytes(b[at..at + 8].try_into().unwrap())
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_ne_bytes(b[at..at + 4].try_into().unwrap())
}

fn c_str_at(b: &[u8], at: usize, max: usize) -> String {
    let s = &b[at..(at + max).min(b.len())];
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).into_owned()
}

fn describe(pid: i32, fd: i32, kind: i32) -> String {
    match kind {
        libc::PROX_FDTYPE_VNODE => info(pid, fd, PROC_PIDFDVNODEPATHINFO, VNODE_SIZE)
            .map_or_else(|e| e, |b| format!("vnode {}", c_str_at(&b, VNODE_PATH, 1024))),
        libc::PROX_FDTYPE_SOCKET => info(pid, fd, PROC_PIDFDSOCKETINFO, SOCKET_SIZE).map_or_else(|e| e, |b| {
            let mut s = format!(
                "socket family={} type={} state={:#x} so={:#x}",
                i32_at(&b, SOCKET_FAMILY),
                i32_at(&b, SOCKET_TYPE),
                u16::from_ne_bytes(b[SOCKET_STATE..SOCKET_STATE + 2].try_into().unwrap()),
                u64_at(&b, SOCKET_SO)
            );
            if i32_at(&b, SOCKET_KIND) == SOCKINFO_UN {
                s.push_str(&format!(
                    " peer={:#x} addr={:?} peer_addr={:?}",
                    u64_at(&b, UN_CONN_SO),
                    c_str_at(&b, UN_ADDR_PATH, 104),
                    c_str_at(&b, UN_CADDR_PATH, 104)
                ));
            }
            s
        }),
        libc::PROX_FDTYPE_PIPE => info(pid, fd, PROC_PIDFDPIPEINFO, PIPE_SIZE).map_or_else(|e| e, |b| {
            format!("pipe handle={:#x} peer={:#x}", u64_at(&b, PIPE_HANDLE), u64_at(&b, PIPE_PEER))
        }),
        libc::PROX_FDTYPE_PSHM => info(pid, fd, PROC_PIDFDPSHMINFO, PSHM_SIZE)
            .map_or_else(|e| e, |b| format!("pshm {}", c_str_at(&b, PSHM_NAME, 1024))),
        libc::PROX_FDTYPE_KQUEUE => "kqueue".to_string(),
        k => format!("type {k}"),
    }
}

/// Two images' tables differ by numbers and addresses on every socket
/// pair; only a descriptor one of them lacks is named.
#[test]
fn the_difference_names_only_the_descriptor_one_side_lacks() {
    let pair = |fd: i32, me: &str, peer: &str| (fd, format!("socket family=1 type=1 state=0x2 so={me} peer={peer} addr=\"\" peer_addr=\"\""));
    let one = FdTable(vec![(5, "kqueue".into()), pair(11, "0x4331", "0x1a2a"), pair(12, "0x1a2a", "0x4331")]);
    let six = FdTable(vec![(5, "kqueue".into()), pair(7, "0xe09b", "0x63e4"), pair(11, "0x63e4", "0xe09b"), (29, "kqueue".into())]);
    assert!(one.missing_from(&six).0.is_empty());
    // a state differs where an address does not: it is no match
    let shut = |fd: i32| (fd, "socket family=1 type=1 state=0x0 so=0x4331 peer=0x0 addr=\"\" peer_addr=\"\"".to_string());
    assert_eq!(FdTable(vec![shut(11)]).missing_from(&FdTable(vec![pair(11, "0x4331", "0x0")])).0, vec![shut(11)]);
    assert_eq!(six.missing_from(&one).0, vec![(29, "kqueue".to_string())]);
}

/// The listing tells kinds apart and names what it can: a socket pair,
/// a pipe, a kqueue and a file of this process each come out as what
/// they are.
#[test]
fn the_fd_table_names_what_each_descriptor_is() {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open("/dev/null").unwrap();
    let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut p = [0i32; 2];
    // SAFETY: room for the two descriptors pipe writes
    assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0);
    // SAFETY: kqueue returns a new descriptor or -1
    let kq = unsafe { libc::kqueue() };
    assert!(kq >= 0);
    let t = fd_table(std::process::id());
    let of = |fd: i32| t.0.iter().find(|(f, _)| *f == fd).map(|(_, w)| w.clone()).unwrap_or_default();
    assert_eq!(of(file.as_raw_fd()), "vnode /dev/null");
    assert!(of(a.as_raw_fd()).starts_with("socket family=1 type=1 "), "{}", of(a.as_raw_fd()));
    assert!(of(a.as_raw_fd()).contains(" peer=0x"), "{}", of(a.as_raw_fd()));
    assert!(of(p[0]).starts_with("pipe handle="), "{}", of(p[0]));
    assert_eq!(of(kq), "kqueue");
    // SAFETY: the three descriptors this test opened
    unsafe {
        libc::close(p[0]);
        libc::close(p[1]);
        libc::close(kq);
    }
}
