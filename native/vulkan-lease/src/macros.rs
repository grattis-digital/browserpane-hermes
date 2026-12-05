// SPDX-License-Identifier: AGPL-3.0-only
//! Fail-closed checks: print the failed condition with its location, exit 1.

use ash::vk;

/// Ends the process like the C `REQUIRE` macro: buffered stdout is flushed,
/// nothing is unwound and the status is 1.
pub fn check_failed(expression: &str, file: &str, line: u32) -> ! {
    eprintln!("check failed: {expression} ({file}:{line})");
    std::process::exit(1)
}

/// Ends the process like the C `VK_OK` macro for a non-success result.
pub fn vulkan_failed(call: &str, status: vk::Result, file: &str, line: u32) -> ! {
    eprintln!("Vulkan {call}: {} ({file}:{line})", status.as_raw());
    std::process::exit(1)
}

/// Requires a condition; otherwise reports it and exits with status 1.
#[macro_export]
macro_rules! require {
    ($condition:expr) => {
        if !($condition) {
            $crate::macros::check_failed(stringify!($condition), file!(), line!())
        }
    };
}

/// Reports an unconditional failure (`REQUIRE(!"message")`) and exits.
#[macro_export]
macro_rules! require_never {
    ($message:literal) => {
        $crate::macros::check_failed(concat!("!\"", $message, "\""), file!(), line!())
    };
}

/// Unwraps an `Option`; `None` is reported like a failed [`require!`].
#[macro_export]
macro_rules! require_some {
    ($value:expr) => {
        match $value {
            Some(value) => value,
            None => $crate::macros::check_failed(stringify!($value), file!(), line!()),
        }
    };
}

/// Unwraps a Vulkan result; otherwise reports the call and exits with status 1.
#[macro_export]
macro_rules! vk_ok {
    ($call:expr) => {
        match $call {
            Ok(value) => value,
            Err(status) => {
                $crate::macros::vulkan_failed(stringify!($call), status, file!(), line!())
            }
        }
    };
}
