//! The two programs a read runs, `/usr/bin/curl` and
//! `/usr/bin/security`, and the stand-ins a test arms for them: on one
//! thread, or for the whole process (a test host whose reads run on a
//! thread of its own).  Without the `seams` feature there is nothing to
//! arm and the real programs always run.

use std::path::PathBuf;

#[derive(Clone, Copy)]
pub(crate) enum Prog {
    Curl,
    Security,
}

impl Prog {
    fn real(self) -> &'static str {
        match self {
            Prog::Curl => "/usr/bin/curl",
            Prog::Security => "/usr/bin/security",
        }
    }
}

#[cfg(any(test, feature = "seams"))]
mod armed {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::Mutex;

    thread_local! {
        pub(super) static LOCAL: RefCell<[Option<PathBuf>; 2]> = const { RefCell::new([None, None]) };
    }
    pub(super) static PROCESS: Mutex<[Option<PathBuf>; 2]> = Mutex::new([None, None]);
}

/// The program to run for `p`.
pub(crate) fn program(p: Prog) -> PathBuf {
    #[cfg(any(test, feature = "seams"))]
    {
        let i = p as usize;
        if let Some(x) = armed::LOCAL.with(|l| l.borrow()[i].clone()) {
            return x;
        }
        if let Some(x) = armed::PROCESS.lock().unwrap_or_else(|e| e.into_inner())[i].clone() {
            return x;
        }
    }
    PathBuf::from(p.real())
}

#[cfg(any(test, feature = "seams"))]
fn with<T>(p: Prog, stand_in: PathBuf, f: impl FnOnce() -> T) -> T {
    armed::LOCAL.with(|l| l.borrow_mut()[p as usize] = Some(stand_in));
    let out = f();
    armed::LOCAL.with(|l| l.borrow_mut()[p as usize] = None);
    out
}

/// Run `f` with `curl` standing in for `/usr/bin/curl` on this thread.
#[cfg(any(test, feature = "seams"))]
pub fn with_curl<T>(curl: PathBuf, f: impl FnOnce() -> T) -> T {
    with(Prog::Curl, curl, f)
}

/// Run `f` with `security` standing in for `/usr/bin/security` on this
/// thread.
#[cfg(any(test, feature = "seams"))]
pub fn with_keychain<T>(security: PathBuf, f: impl FnOnce() -> T) -> T {
    with(Prog::Security, security, f)
}

/// Stand-ins for every thread of this process from now on.
#[cfg(any(test, feature = "seams"))]
pub fn arm_process(curl: PathBuf, security: PathBuf) {
    *armed::PROCESS.lock().unwrap_or_else(|e| e.into_inner()) = [Some(curl), Some(security)];
}
