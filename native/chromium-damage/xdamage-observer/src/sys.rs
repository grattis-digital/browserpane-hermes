// SPDX-License-Identifier: BSD-3-Clause
//! The two libc calls the observer needs beyond `std`: `poll` and `signal`.
use std::ffi::{c_int, c_short, c_ulong, c_void};

/// POSIX `struct pollfd`. Size 8 and offsets 0/4/6 were compared with
/// `<poll.h>` in the Debian build image.
#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

const STDIN: c_int = 0;
const POLLIN: c_short = 0x01;
const POLLERR: c_short = 0x08;
const POLLHUP: c_short = 0x10;
const POLLNVAL: c_short = 0x20;
const SIGPIPE: c_int = 13;

unsafe extern "C" {
    fn poll(fds: *mut PollFd, count: c_ulong, timeout_ms: c_int) -> c_int;
    fn signal(signal: c_int, handler: *mut c_void) -> *mut c_void;
}

pub(crate) struct Readiness {
    /// The X connection reported an error, hangup or invalid descriptor.
    pub display_failed: bool,
    /// Standard input became readable or was closed by the harness.
    pub stop_requested: bool,
}

/// Waits for the X connection or standard input; `None` if `poll` failed.
pub(crate) fn wait(display_fd: c_int, timeout_ms: c_int) -> Option<Readiness> {
    let mut fds = [
        PollFd {
            fd: display_fd,
            events: POLLIN,
            revents: 0,
        },
        PollFd {
            fd: STDIN,
            events: POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: `fds` is an exclusively borrowed array of exactly two `pollfd`
    // entries, which the kernel only updates during the call.
    if unsafe { poll(fds.as_mut_ptr(), 2, timeout_ms) } < 0 {
        return None;
    }
    Some(Readiness {
        display_failed: fds[0].revents & (POLLERR | POLLHUP | POLLNVAL) != 0,
        stop_requested: fds[1].revents & (POLLIN | POLLHUP) != 0,
    })
}

/// Rust ignores `SIGPIPE` at startup. The harness contract is the plain C one:
/// a reader that goes away ends this process by signal.
pub(crate) fn restore_default_sigpipe() {
    // SAFETY: a null handler is `SIG_DFL`; this runs once, before any other
    // thread exists, and installs no Rust code as a handler.
    unsafe { signal(SIGPIPE, std::ptr::null_mut()) };
}
