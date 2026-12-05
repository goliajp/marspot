//! Unix sockets at paths longer than `sockaddr_un` declares.
//!
//! `sun_path` is declared as 104 bytes, and std refuses any longer path
//! ("path must be shorter than SUN_LEN").  The macOS kernel reads the
//! address length from `sun_len` and takes a path up to
//! `SOCK_MAXADDRLEN` (255) less the two header bytes and the NUL, so a
//! state dir under a long sandbox or a long `$HOME` still gets its
//! sockets: past what std takes, the address is built here at its real
//! length.  Past what the kernel takes, the error names the path.
//!
//! On macOS every socket is made here, short paths too: there is no
//! `SOCK_CLOEXEC`, and a socket std's bind or connect makes sits without
//! the flag for a moment outside `exec_lock`, where a self-exec on
//! another thread could carry it into the next image. Here it is made
//! and marked under the lock.

use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

/// The longest path std binds or connects to: `sun_path` less the NUL.
#[cfg(target_os = "macos")]
pub const STD_MAX: usize = 103;
/// The longest path std binds or connects to: `sun_path` less the NUL.
#[cfg(not(target_os = "macos"))]
pub const STD_MAX: usize = 107;

/// The longest path the kernel takes: `SOCK_MAXADDRLEN` less `sun_len`,
/// `sun_family` and the NUL.
#[cfg(target_os = "macos")]
pub const KERNEL_MAX: usize = 252;
#[cfg(not(target_os = "macos"))]
pub const KERNEL_MAX: usize = STD_MAX;

/// `UnixListener::bind`, for any path the kernel takes.
pub fn bind(path: impl AsRef<Path>) -> io::Result<UnixListener> {
    let path = path.as_ref();
    #[cfg(not(target_os = "macos"))]
    if path.as_os_str().len() <= STD_MAX {
        return UnixListener::bind(path);
    }
    long::bind(path)
}

/// `UnixStream::connect`, for any path the kernel takes.
pub fn connect(path: impl AsRef<Path>) -> io::Result<UnixStream> {
    let path = path.as_ref();
    #[cfg(not(target_os = "macos"))]
    if path.as_os_str().len() <= STD_MAX {
        return UnixStream::connect(path);
    }
    long::connect(path)
}

fn too_long(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "socket path is {} bytes, longer than the {KERNEL_MAX} a unix socket address holds: {}",
            path.as_os_str().len(),
            path.display()
        ),
    )
}

#[cfg(not(target_os = "macos"))]
mod long {
    use super::*;

    pub(super) fn bind(path: &Path) -> io::Result<UnixListener> {
        Err(too_long(path))
    }

    pub(super) fn connect(path: &Path) -> io::Result<UnixStream> {
        Err(too_long(path))
    }
}

#[cfg(target_os = "macos")]
mod long {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// A `sockaddr_un` as long as the kernel takes, aligned for it.
    struct Addr {
        buf: [u64; 32],
        len: usize,
    }

    impl Addr {
        fn new(path: &Path) -> io::Result<Addr> {
            let bytes = path.as_os_str().as_encoded_bytes();
            if bytes.len() > KERNEL_MAX {
                return Err(too_long(path));
            }
            if bytes.contains(&0) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket path contains a NUL byte"));
            }
            let mut a = Addr { buf: [0; 32], len: 2 + bytes.len() + 1 };
            // SAFETY: buf is 256 plain bytes, and len <= 255 was checked above
            let raw = unsafe { std::slice::from_raw_parts_mut(a.buf.as_mut_ptr().cast::<u8>(), 256) };
            raw[0] = a.len as u8;
            raw[1] = marspot_sys::AF_UNIX as u8;
            raw[2..2 + bytes.len()].copy_from_slice(bytes);
            Ok(a)
        }

        fn ptr(&self) -> *const marspot_sys::sockaddr {
            self.buf.as_ptr().cast()
        }
    }

    fn socket() -> io::Result<OwnedFd> {
        let fd = crate::exec_lock::creating(|| {
            // SAFETY: plain socket(2); the fd is owned from here on
            let fd = unsafe { marspot_sys::socket(marspot_sys::AF_UNIX, marspot_sys::SOCK_STREAM, 0) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: fd was just opened and is owned by nothing else
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            // SAFETY: fcntl on the fd opened above
            match unsafe { marspot_sys::fcntl(fd.as_raw_fd(), marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) } {
                0 => Ok(fd),
                _ => Err(io::Error::last_os_error()),
            }
        })?;
        let one: marspot_sys::c_int = 1;
        // SAFETY: setsockopt on the fd opened above, with a live c_int
        let ok = unsafe {
            marspot_sys::setsockopt(
                fd.as_raw_fd(),
                marspot_sys::SOL_SOCKET,
                marspot_sys::SO_NOSIGPIPE,
                (&raw const one).cast(),
                size_of::<marspot_sys::c_int>() as marspot_sys::socklen_t,
            ) == 0
        };
        if !ok {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }

    pub(super) fn bind(path: &Path) -> io::Result<UnixListener> {
        let addr = Addr::new(path)?;
        let fd = socket()?;
        // SAFETY: addr holds addr.len initialised bytes of a sockaddr_un
        let ok = unsafe {
            marspot_sys::bind(fd.as_raw_fd(), addr.ptr(), addr.len as marspot_sys::socklen_t) == 0
                && marspot_sys::listen(fd.as_raw_fd(), marspot_sys::SOMAXCONN) == 0
        };
        if !ok {
            return Err(io::Error::last_os_error());
        }
        Ok(UnixListener::from(fd))
    }

    pub(super) fn connect(path: &Path) -> io::Result<UnixStream> {
        let addr = Addr::new(path)?;
        let fd = socket()?;
        // SAFETY: addr holds addr.len initialised bytes of a sockaddr_un
        if unsafe { marspot_sys::connect(fd.as_raw_fd(), addr.ptr(), addr.len as marspot_sys::socklen_t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(UnixStream::from(fd))
    }
}

#[cfg(test)]
#[path = "uds_path_tests.rs"]
mod tests;
