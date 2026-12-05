// SPDX-License-Identifier: AGPL-3.0-only
//! Worker supervision against real processes: clean exit, crash, SIGKILL,
//! a stopped worker, idle progress, the health protocol and stale sockets.
//!
//! A plain `main` (`harness = false`): it forks, so it must stay
//! single-threaded.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};

use bpane_vulkan_lease::live::watch::{health_check, health_open, health_reply, pulse, supervise};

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
        "GPU watchdog: clean exit, crash, SIGKILL, stuck worker, idle progress, live health and stale socket passed"
    );
}
