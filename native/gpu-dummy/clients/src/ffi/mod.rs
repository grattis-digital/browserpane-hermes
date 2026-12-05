// SPDX-License-Identifier: AGPL-3.0-only
//! Hand-declared bindings for small, stable C APIs without an established crate.
//!
//! Xlib, XRandR, MIT-SHM and Present come from the `x11` crate and the core
//! X protocol from the `xcb` crate. Only flat scalar/pointer entry points and
//! a few fixed-size structs (with compile-time size assertions) live here.

pub(crate) mod drm;
pub(crate) mod epoxy_egl;
pub(crate) mod epoxy_gl;
pub(crate) mod xcb_raw;
pub(crate) mod xdamage;

/// Declares libepoxy dispatch pointers and same-named call wrappers.
///
/// libepoxy exports every entry point as a function pointer variable
/// (`epoxy_glClear`) that lazily resolves the real library on first use. This
/// keeps the C probes' behavior: starting a binary does not require the GLES
/// or EGL runtime, only calling into it does.
macro_rules! epoxy_api {
    ($( fn $name:ident = $symbol:ident ( $($arg:ident : $ty:ty),* ) $(-> $ret:ty)? ; )*) => {
        #[link(name = "epoxy")]
        unsafe extern "C" {
            $( static mut $symbol: unsafe extern "C" fn($($arg: $ty),*) $(-> $ret)?; )*
        }
        $(
            /// # Safety
            ///
            /// Same contract as the C entry point of this name: valid pointers
            /// and, for GL, a context current on the calling thread.
            #[allow(non_snake_case, clippy::too_many_arguments)]
            pub(crate) unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
                // SAFETY: libepoxy stores a valid entry of this signature at
                // load time and only ever replaces it with the resolved entry
                // of the same signature, exactly as the C macro expansion
                // reads it; the caller upholds the C function's own contract.
                unsafe {
                    let entry = (&raw const $symbol).read();
                    entry($($arg),*)
                }
            }
        )*
    };
}
pub(crate) use epoxy_api;
