// SPDX-License-Identifier: AGPL-3.0-only
//! Worker supervision against real processes: clean exit, crash, SIGKILL,
//! a stopped worker, idle progress, a receiver that disconnects mid-stream,
//! the health protocol and stale sockets.
//!
//! A plain `main` (`harness = false`): it forks, so it must stay
//! single-threaded.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};

use bpane_gpu_clients::process::restore_default_sigpipe;
use bpane_vulkan_lease::live::watch::{health_check, health_open, health_reply, pulse, supervise};
use bpane_vulkan_lease::live::{live_read, live_write};

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn pause(milliseconds: i32) {
    // SAFETY: polling zero descriptors only sleeps.
    unsafe { libc::poll(std::ptr::null_mut(), 0, milliseconds) };
}

/// The forked worker of one case; never returns.
fn worker(mode: u32, heartbeat: BorrowedFd<'_>) -> ! {
    // SAFETY: `_exit` and `raise` are async-signal-safe in the forked child.
    unsafe {
        match mode {
            0 => libc::_exit(0),
            1 => libc::_exit(7),
            2 => {
                libc::raise(libc::SIGKILL);
                libc::_exit(99)
            }
            3 => {
                libc::raise(libc::SIGSTOP);
                libc::_exit(99)
            }
            _ => {}
        }
    }
    let mut last = 0.0;
    for _ in 0..25 {
        assert!(pulse(Some(heartbeat), &mut last));
        pause(100); // Idle screen, no GPU pixels and no traffic.
    }
    // SAFETY: ends the child without unwinding into the parent's state.
    unsafe { libc::_exit(0) }
}

fn worker_case(health: BorrowedFd<'_>, mode: u32) {
    let mut ends = [-1; 2];
    // SAFETY: `ends` is a writable array of two descriptors.
    let piped = unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) };
    assert_eq!(piped, 0);
    // SAFETY: pipe2 succeeded, so both descriptors are open and unowned.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    // SAFETY: this test process is single-threaded.
    let child = unsafe { libc::fork() };
    assert!(child >= 0);
    if child == 0 {
        drop(read);
        worker(mode, write.as_fd());
    }
    drop(write);
    let result = supervise(
        child,
        read.as_fd(),
        health,
        if mode == 3 { 200 } else { 1500 },
    );
    assert_eq!(result, i32::from(!(mode == 0 || mode == 4)), "mode {mode}");
    drop(read);
    let mut status = 0;
    // SAFETY: non-blocking reap; the supervisor must already have reaped.
    let reaped = unsafe { libc::waitpid(child, &raw mut status, libc::WNOHANG) };
    assert!(reaped == -1 && errno() == libc::ECHILD, "mode {mode}");
}

/// The forked worker of a disconnect case: `stream` becomes stdin and stdout
/// and `SIGPIPE` keeps its default action, as in the real probe. Exits 0 only
/// if the vanished receiver is reported as the end of the session, also by a
/// later write.
fn disconnecting_worker(stream: OwnedFd, mid_write: bool) -> ! {
    restore_default_sigpipe();
    // SAFETY: plain descriptor calls in the single-threaded child; `stream`
    // is open and 0/1 are valid dup2 targets.
    let wired = unsafe {
        libc::dup2(stream.as_raw_fd(), libc::STDIN_FILENO) >= 0
            && libc::dup2(stream.as_raw_fd(), libc::STDOUT_FILENO) >= 0
    };
    drop(stream);
    // Far more than a socket buffer holds, or a small packet the receiver
    // then leaves unread while this worker waits for its ACK.
    let packet = vec![0x5au8; if mid_write { 4 << 20 } else { 4096 }];
    let written = live_write(&packet);
    let status = if !wired {
        2
    } else if written.is_ok() == mid_write {
        3
    } else if live_read().is_some() {
        4
    } else if live_write(&packet).is_ok() {
        5 // Writing to the dead socket must fail without raising SIGPIPE.
    } else {
        0
    };
    // SAFETY: ends the child without unwinding into the parent's state.
    unsafe { libc::_exit(status) }
}

/// The receiver closes without reading while the worker is inside a packet
/// write (`mid_write`) or waiting for a command with its output unread. Both
/// must look like a clean exit to the supervisor, which otherwise restarts
/// the display generation.
fn disconnect_case(health: BorrowedFd<'_>, mid_write: bool) {
    let (worker, receiver) = std::os::unix::net::UnixStream::pair().expect("socketpair");
    let mut ends = [-1; 2];
    // SAFETY: `ends` is a writable array of two descriptors.
    let piped = unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) };
    assert_eq!(piped, 0);
    // SAFETY: pipe2 succeeded, so both descriptors are open and unowned.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    // SAFETY: this test process is single-threaded.
    let child = unsafe { libc::fork() };
    assert!(child >= 0);
    if child == 0 {
        drop((receiver, read));
        disconnecting_worker(worker.into(), mid_write);
    }
    drop((worker, write));
    let mut arrived = libc::pollfd {
        fd: receiver.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `arrived` is one live, writable pollfd.
    assert!(unsafe { libc::poll(&raw mut arrived, 1, 2000) } > 0);
    pause(100); // The worker is now blocked in its write or its read.
    drop(receiver); // Nothing was read.
    let result = supervise(child, read.as_fd(), health, 1500);
    assert_eq!(result, 0, "receiver disconnect, mid_write {mid_write}");
}

/// A separate process asks for health and must see exactly `healthy`.
fn health_case(health: BorrowedFd<'_>, path: &str, healthy: bool) {
    // SAFETY: this test process is single-threaded.
    let peer = unsafe { libc::fork() };
    assert!(peer >= 0);
    if peer == 0 {
        let expected = i32::from(!healthy);
        // SAFETY: ends the child without unwinding into the parent's state.
        unsafe { libc::_exit(i32::from(health_check(path) != expected)) }
    }
    let mut ready = libc::pollfd {
        fd: health.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `ready` is one live, writable pollfd.
    assert!(unsafe { libc::poll(&raw mut ready, 1, 2000) } > 0);
    health_reply(health, healthy);
    let mut status = 0;
    // SAFETY: blocking reap of our own child.
    assert_eq!(unsafe { libc::waitpid(peer, &raw mut status, 0) }, peer);
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
}

fn main() {
    let mut template = *b"/tmp/bpane-watch-XXXXXX\0";
    // SAFETY: `template` is a writable NUL-terminated mkdtemp template.
    assert!(!unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null());
    let dir = std::str::from_utf8(&template[..template.len() - 1])
        .expect("ASCII path")
        .to_owned();
    let path = format!("{dir}/health.sock");
    let health = health_open(&path).expect("health socket");
    let node = std::fs::symlink_metadata(&path).expect("socket inode");
    assert!(node.file_type().is_socket() && node.permissions().mode() & 0o077 == 0);
    for mode in 0..5 {
        worker_case(health.as_fd(), mode);
    }
    for mid_write in [true, false] {
        disconnect_case(health.as_fd(), mid_write);
    }
    for healthy in [false, true] {
        health_case(health.as_fd(), &path, healthy);
    }
    // Merely retaining the socket inode is not liveness.
    assert_eq!(health_check(&path), 1);
    drop(health);
    std::fs::remove_file(&path).expect("unlink socket");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("regular file");
    assert!(health_open(&path).is_none());
    std::fs::remove_file(&path).expect("unlink file");
    std::os::unix::fs::symlink("missing", &path).expect("dangling symlink");
    assert!(health_open(&path).is_none());
    std::fs::remove_file(&path).expect("unlink symlink");
    std::fs::remove_dir(&dir).expect("rmdir");
    println!(
        "GPU watchdog: clean exit, crash, SIGKILL, stuck worker, idle progress, receiver disconnect, live health and stale socket passed"
    );
}
