// SPDX-License-Identifier: AGPL-3.0-only
//! Process-level behavior the C programs had by default.

/// Restores the default `SIGPIPE` action.
///
/// The Rust runtime ignores `SIGPIPE` at startup. The C programs kept the
/// default, so a vanished reader of stdout or of a stream socket terminated
/// them with the signal; supervisors and harnesses observe that wait status.
/// Call this first in `main`, before any thread or descriptor exists.
pub fn restore_default_sigpipe() {
    // SAFETY: `signal` with `SIG_DFL` installs no handler and only changes
    // the disposition of a signal this process does not otherwise handle.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
}
