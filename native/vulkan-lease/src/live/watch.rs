// SPDX-License-Identifier: AGPL-3.0-only
//! Worker supervision: heartbeat deadline, health socket and bounded stop.
//!
//! Everything here is fork-safe and free of Vulkan; `tests/watch.rs`
//! exercises it with real processes.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};

use bpane_gpu_clients::clock::clock_ms;

use super::io::errno;

/// Health socket of the listening supervisor.
pub const HEALTH_PATH: &str = "/tmp/.X11-unix/bpane-gpu-health.sock";

/// Monotonic milliseconds, or a negative value if the clock is unavailable.
fn now_ms() -> f64 {
    clock_ms(libc::CLOCK_MONOTONIC).unwrap_or(-1.0)
}

fn pause(milliseconds: i32) {
    // SAFETY: polling zero descriptors only sleeps.
    unsafe { libc::poll(std::ptr::null_mut(), 0, milliseconds) };
}

fn uid() -> libc::uid_t {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// A `sockaddr_un` for `path`, or `None` if it does not fit.
pub(super) fn unix_address(path: &str) -> Option<libc::sockaddr_un> {
    // SAFETY: all-zero bytes are a valid `sockaddr_un`.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if path.len() >= address.sun_path.len() || path.as_bytes().contains(&0) {
        return None;
    }
    for (target, byte) in address.sun_path.iter_mut().zip(path.bytes()) {
        *target = byte as libc::c_char;
    }
    Some(address)
}

const ADDRESS_BYTES: libc::socklen_t = size_of::<libc::sockaddr_un>() as libc::socklen_t;

/// A new `AF_UNIX` stream socket with `flags` or-ed into its type.
pub(super) fn unix_socket(flags: i32) -> Option<OwnedFd> {
    // SAFETY: socket creates a new descriptor or fails.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | flags,
            0,
        )
    };
    // SAFETY: a non-negative result is a fresh descriptor owned by the caller.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Removes a stale socket owned by this user; anything else in the way fails.
pub(super) fn remove_stale_socket(path: &str) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(old) => {
            old.file_type().is_socket() && old.uid() == uid() && std::fs::remove_file(path).is_ok()
        }
        Err(error) => error.raw_os_error() == Some(libc::ENOENT),
    }
}

/// Binds `socket` to `address` with a private (0600-equivalent) mode.
pub(super) fn bind_private(socket: BorrowedFd<'_>, address: &libc::sockaddr_un) -> bool {
    // SAFETY: umask only swaps the process mask, restored right after;
    // `address` is a live `sockaddr_un` of `ADDRESS_BYTES` bytes.
    unsafe {
        let mask = libc::umask(0o077);
        let bound = libc::bind(
            socket.as_raw_fd(),
            std::ptr::from_ref(address).cast(),
            ADDRESS_BYTES,
        );
        libc::umask(mask);
        bound == 0
    }
}

/// Whether the peer of `socket` runs as this user.
pub(super) fn peer_is_self(socket: BorrowedFd<'_>) -> bool {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `peer` and `length` are live and describe a `ucred`.
    let status = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &raw mut length,
        )
    };
    status == 0 && length as usize == size_of::<libc::ucred>() && peer.uid == uid()
}

/// Accepts one connection, or `None` (errno is left for the caller).
pub(super) fn accept(listener: BorrowedFd<'_>, flags: i32) -> Option<OwnedFd> {
    // SAFETY: null address arguments are allowed; accept4 returns a new
    // descriptor or fails.
    let fd = unsafe {
        libc::accept4(
            listener.as_raw_fd(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            libc::SOCK_CLOEXEC | flags,
        )
    };
    // SAFETY: a non-negative result is a fresh descriptor owned by the caller.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Creates the non-blocking health listener at `path`.
pub fn health_open(path: &str) -> Option<OwnedFd> {
    let address = unix_address(path)?;
    if !remove_stale_socket(path) {
        return None;
    }
    let socket = unix_socket(libc::SOCK_NONBLOCK)?;
    if !bind_private(socket.as_fd(), &address) {
        return None;
    }
    // SAFETY: `socket` is an open, bound stream socket.
    let listening = unsafe { libc::listen(socket.as_raw_fd(), 8) } == 0;
    listening.then_some(socket)
}

/// Answers one pending health connection without ever blocking.
pub fn health_reply(listener: BorrowedFd<'_>, healthy: bool) {
    // A health client cannot block capture or create an unbounded connection list.
    let Some(client) = accept(listener, libc::SOCK_NONBLOCK) else {
        return;
    };
    if peer_is_self(client.as_fd()) {
        let reply: &[u8; 8] = if healthy { b"BPH1 OK\n" } else { b"BPH1 NO\n" };
        // SAFETY: `reply` is readable for eight bytes; the result is ignored
        // on purpose, a slow or gone client simply gets no answer.
        unsafe {
            libc::send(
                client.as_raw_fd(),
                reply.as_ptr().cast(),
                8,
                libc::MSG_NOSIGNAL,
            )
        };
    }
}

/// Reads the supervisor's reply until end of stream or the deadline.
fn read_health(socket: BorrowedFd<'_>) -> i32 {
    let mut reply = [0u8; 9];
    let mut at = 0usize;
    let deadline = now_ms() + 1500.0;
    while at < reply.len() {
        let remaining = deadline - now_ms();
        if remaining <= 0.0 {
            break;
        }
        let mut wait = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `wait` is one live, writable pollfd.
        let ready = unsafe { libc::poll(&raw mut wait, 1, remaining as i32) };
        if ready < 0 && errno() == libc::EINTR {
            continue;
        }
        if ready <= 0 {
            break;
        }
        let space = &mut reply[at..];
        // SAFETY: `space` is writable for its whole length during the call.
        let n = unsafe { libc::read(socket.as_raw_fd(), space.as_mut_ptr().cast(), space.len()) };
        if n < 0 && matches!(errno(), libc::EINTR | libc::EAGAIN) {
            continue;
        }
        if n < 0 {
            break;
        }
        if n == 0 {
            return i32::from(!(at == 8 && &reply[..8] == b"BPH1 OK\n"));
        }
        at += n as usize;
    }
    1
}

/// `--health`: 0 only if a live supervisor of this user answers `BPH1 OK`.
pub fn health_check(path: &str) -> i32 {
    let Some(address) = unix_address(path) else {
        return 1;
    };
    let Some(socket) = unix_socket(libc::SOCK_NONBLOCK) else {
        return 1;
    };
    // SAFETY: `address` is a live `sockaddr_un` of `ADDRESS_BYTES` bytes.
    let connected = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            (&raw const address).cast(),
            ADDRESS_BYTES,
        )
    } == 0;
    if !connected || !peer_is_self(socket.as_fd()) {
        return 1;
    }
    read_health(socket.as_fd())
}

/// Sends at most one heartbeat byte per second; `false` if the pipe is gone.
pub fn pulse(fd: Option<BorrowedFd<'_>>, last: &mut f64) -> bool {
    let Some(fd) = fd else { return true }; // Standalone synthetic --serve owns no supervisor.
    let now = now_ms();
    if now < 0.0 {
        return false;
    }
    if now - *last < 1000.0 {
        return true;
    }
    let beat = 1u8;
    // SAFETY: one readable byte is written to an open descriptor.
    let sent = unsafe { libc::write(fd.as_raw_fd(), (&raw const beat).cast(), 1) };
    if sent == 1 {
        *last = now;
        return true;
    }
    sent < 0 && matches!(errno(), libc::EAGAIN | libc::EINTR)
}

/// SIGTERM, up to two seconds of grace, then SIGKILL and reap.
fn stop_child(child: libc::pid_t) {
    let mut status = 0;
    // SAFETY: signalling and reaping our own child process.
    unsafe {
        libc::kill(child, libc::SIGTERM);
        let deadline = now_ms() + 2000.0;
        while now_ms() < deadline {
            let done = libc::waitpid(child, &raw mut status, libc::WNOHANG);
            if done == child || (done < 0 && errno() == libc::ECHILD) {
                return;
            }
            pause(20);
        }
        libc::kill(child, libc::SIGKILL);
        while libc::waitpid(child, &raw mut status, 0) < 0 && errno() == libc::EINTR {}
    }
}

/// Watches one worker until it exits or stops making progress.
///
/// Returns 0 for a clean exit and 1 for a crash, a signal or a missed
/// `deadline_ms` heartbeat deadline (the worker is then stopped and reaped).
pub fn supervise(
    child: libc::pid_t,
    heartbeat: BorrowedFd<'_>,
    health: BorrowedFd<'_>,
    deadline_ms: u32,
) -> i32 {
    let mut seen = now_ms();
    loop {
        let mut status = 0;
        // SAFETY: non-blocking reap of our own child.
        let done = unsafe { libc::waitpid(child, &raw mut status, libc::WNOHANG) };
        if done == child {
            if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
                return 0;
            }
            eprintln!("GPU worker failed: status={status}; restarting display generation");
            return 1;
        }
        if done < 0 && errno() != libc::EINTR {
            return 1;
        }
        let now = now_ms();
        if now < 0.0 || now - seen >= f64::from(deadline_ms) {
            eprintln!("GPU worker progress timed out; restarting display generation");
            health_reply(health, false);
            stop_child(child);
            return 1;
        }
        let mut fds = [heartbeat, health].map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: `fds` is a live array of two pollfds.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, 100) };
        if ready < 0 && errno() != libc::EINTR {
            stop_child(child);
            return 1;
        }
        if fds[0].revents & libc::POLLIN != 0 {
            let mut bytes = [0u8; 64];
            // SAFETY: `bytes` is writable for its whole length.
            let n = unsafe {
                libc::read(
                    heartbeat.as_raw_fd(),
                    bytes.as_mut_ptr().cast(),
                    bytes.len(),
                )
            };
            if n > 0 {
                seen = now_ms();
            }
        }
        if fds[1].revents & libc::POLLIN != 0 {
            health_reply(health, true);
        }
        // Closed pipe while the process is tearing down must not busy-spin.
        if fds[0].revents & libc::POLLHUP != 0 {
            pause(20);
        }
    }
}
