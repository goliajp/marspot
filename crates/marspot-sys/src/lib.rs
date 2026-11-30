//! The system calls, constants and structs the zero-GUI crates use,
//! declared by hand.
//!
//! Names and signatures follow the C headers (and therefore the `libc`
//! crate), so a call site reads the same as the man page.  Only what a
//! caller in this workspace uses is here; add a binding together with
//! its first caller, and add the struct or constant to the layout tests
//! in `tests/layout/` in the same change.
//!
//! Two targets: macOS, where everything is used, and Linux (glibc,
//! 64-bit), where only the portable part of marspot-term is built.
//! Every struct is `#[repr(C)]` with the header's field order, and
//! `tests/layout/` compares each field's offset, size and alignment and
//! every constant's value against the `libc` crate at compile time.

#![no_std]
#![allow(non_camel_case_types)]

pub use core::ffi::{
    c_char, c_double, c_int, c_long, c_short, c_uchar, c_uint, c_ulong, c_ushort, c_void,
};

pub type size_t = usize;
pub type ssize_t = isize;
pub type intptr_t = isize;
pub type uintptr_t = usize;
pub type pid_t = i32;
pub type uid_t = u32;
pub type gid_t = u32;
pub type id_t = c_uint;
pub type off_t = i64;
pub type time_t = c_long;
pub type socklen_t = u32;
pub type sighandler_t = size_t;
pub type cc_t = c_uchar;

mod posix;
pub use posix::*;

#[cfg(target_os = "macos")]
mod darwin;
#[cfg(target_os = "macos")]
pub use darwin::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
