//! Thread spawning with one copy of std's spawn machinery.
//!
//! `std::thread::Builder::spawn` is generic over the closure, so every
//! thread a binary starts carries its own copy of the spawn path, the
//! start shim and their drop glue.  These wrappers box the closure and
//! hand it to a single non-generic spawn, so that code exists once.
//! Same names, same stack sizes, same errors and panics as std; the
//! cost is one small allocation per thread started.
//!
//! Only for threads whose closure returns `()`: a thread that returns a
//! value keeps std's typed `JoinHandle<T>`.

use std::io;
use std::thread::JoinHandle;

type Job = Box<dyn FnOnce() + Send + 'static>;

/// `std::thread::Builder` for closures that return `()`.
#[derive(Debug, Default)]
#[must_use = "must eventually spawn the thread"]
pub struct Builder {
    name: Option<String>,
    stack_size: Option<usize>,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn name(mut self, name: String) -> Self {
        self.name = Some(name);
        self
    }

    pub fn stack_size(mut self, size: usize) -> Self {
        self.stack_size = Some(size);
        self
    }

    #[inline]
    pub fn spawn<F>(self, f: F) -> io::Result<JoinHandle<()>>
    where
        F: FnOnce() + Send + 'static,
    {
        spawn_job(self.name, self.stack_size, Box::new(f))
    }
}

/// `std::thread::spawn` for closures that return `()`; panics where it
/// panics.
#[inline]
pub fn spawn<F>(f: F) -> JoinHandle<()>
where
    F: FnOnce() + Send + 'static,
{
    spawn_job(None, None, Box::new(f)).expect("failed to spawn thread")
}

#[inline(never)]
fn spawn_job(name: Option<String>, stack_size: Option<usize>, job: Job) -> io::Result<JoinHandle<()>> {
    let mut b = std::thread::Builder::new();
    if let Some(name) = name {
        b = b.name(name);
    }
    if let Some(size) = stack_size {
        b = b.stack_size(size);
    }
    b.spawn(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_thread_runs_with_its_name() {
        let h = Builder::new()
            .name("threads-test".into())
            .stack_size(256 * 1024)
            .spawn(|| assert_eq!(std::thread::current().name(), Some("threads-test")))
            .unwrap();
        h.join().unwrap();
    }

    #[test]
    fn a_panic_reaches_join() {
        let h = spawn(|| panic!("boom"));
        assert!(h.join().is_err());
    }
}
