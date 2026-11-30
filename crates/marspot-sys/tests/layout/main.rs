//! Every struct, type alias, constant and function of marspot-sys
//! against the `libc` crate.
//!
//! The comparisons are `const` items, so they are decided when this file
//! compiles: `cargo check --tests --target <linux target>` checks the
//! Linux layouts on a Mac without running anything.  Each group sits in a
//! `#[test]` so a run lists what was compared.

#![allow(non_camel_case_types)]

use core::mem::{align_of, size_of};

/// The size and alignment of a field's type, from a projection that is
/// never called (it only fixes the type).
pub const fn field<S, F>(_: fn(*const S) -> *const F) -> (usize, usize) {
    (size_of::<F>(), align_of::<F>())
}

/// Compiles only when both projections yield the very same type: a
/// field that changes signedness or width fails here even when its size
/// and alignment would not.
pub const fn same_type<A, B, T>(_: fn(*const A) -> *const T, _: fn(*const B) -> *const T) {}

/// Size, alignment, and each named field's offset, size, alignment and
/// type.  A field whose type is itself a struct (a distinct type in each
/// crate) goes under `nested`: its offset, size and alignment are
/// compared here and its own fields by that struct's own test.
macro_rules! same_struct {
    ($test:ident, $name:ident { $($f:ident),* $(,)? } $(nested { $($n:ident),* $(,)? })?) => {
        #[test]
        fn $test() {
            const _: () = {
                assert!(::core::mem::size_of::<::marspot_sys::$name>() == ::core::mem::size_of::<::libc::$name>());
                assert!(::core::mem::align_of::<::marspot_sys::$name>() == ::core::mem::align_of::<::libc::$name>());
                $(
                    assert!(::core::mem::offset_of!(::marspot_sys::$name, $f) == ::core::mem::offset_of!(::libc::$name, $f));
                    crate::same_type(
                        |p: *const ::marspot_sys::$name| unsafe { &raw const (*p).$f },
                        |p: *const ::libc::$name| unsafe { &raw const (*p).$f },
                    );
                )*
                $($(
                    assert!(::core::mem::offset_of!(::marspot_sys::$name, $n) == ::core::mem::offset_of!(::libc::$name, $n));
                    let a = crate::field(|p: *const ::marspot_sys::$name| unsafe { &raw const (*p).$n });
                    let b = crate::field(|p: *const ::libc::$name| unsafe { &raw const (*p).$n });
                    assert!(a.0 == b.0 && a.1 == b.1);
                )*)?
            };
        }
    };
}

/// The alias is the very same type as libc's, not just the same size.
macro_rules! same_types {
    ($test:ident: $($t:ident),* $(,)?) => {
        #[test]
        fn $test() {
            $( const _: fn(*const ::marspot_sys::$t) -> *const ::libc::$t = |x| x; )*
        }
    };
}

/// Same value and, because `==` needs it, the same type.
macro_rules! same_consts {
    ($test:ident: $($c:ident),* $(,)?) => {
        #[test]
        fn $test() {
            $( const _: () = assert!(::marspot_sys::$c == ::libc::$c); )*
        }
    };
}

/// Each function coerces to the written pointer type, once with this
/// crate's types and once with libc's: the two declarations agree in
/// arity, variadic-ness and every argument type.
macro_rules! same_fns {
    ($test:ident: $($f:ident: fn($($a:ty),* $(; $dots:tt)?) -> $r:ty;)*) => {
        #[test]
        fn $test() {
            mod ours {
                #[allow(unused_imports)]
                use marspot_sys::*;
                $( const _: unsafe extern "C" fn($($a),* $(, $dots)?) -> $r = $f; )*
            }
            mod theirs {
                #[allow(unused_imports)]
                use libc::*;
                $( const _: unsafe extern "C" fn($($a),* $(, $dots)?) -> $r = $f; )*
            }
        }
    };
}

mod common;
#[cfg(target_os = "macos")]
mod darwin;
#[cfg(target_os = "linux")]
mod linux;
