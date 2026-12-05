// SPDX-License-Identifier: AGPL-3.0-only
//! `--listen`: accept one same-user receiver at a time and run each in a
//! forked, supervised worker process.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};

use super::io::errno;
use super::main::live_main;
use super::watch::{self, HEALTH_PATH};
use crate::pipeline::Pipeline;
use crate::require;

const TAIL_PATH: &str = "/tmp/.X11-unix/bpane-gpu-tail.sock";
const SERVICE_UID: libc::uid_t = 10000;
/// A worker that sends no heartbeat for this long is replaced.
const PROGRESS_DEADLINE_MS: u32 = 15000;

fn uid() -> libc::uid_t {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Binds the private receiver socket, replacing only our own stale socket.
fn bind_server() -> OwnedFd {
    require!(uid() == SERVICE_UID);
    match std::fs::symlink_metadata(TAIL_PATH) {
        Ok(existing) => {
            require!(existing.file_type().is_socket() && existing.uid() == uid());
            require!(std::fs::remove_file(TAIL_PATH).is_ok());
        }
        Err(error) => require!(error.raw_os_error() == Some(libc::ENOENT)),
    }
    let server = watch::unix_socket(0);
    require!(server.is_some());
    let address = watch::unix_address(TAIL_PATH);
    require!(address.is_some());
    let (Some(server), Some(address)) = (server, address) else {
        std::process::exit(1)
    };
    require!(watch::bind_private(server.as_fd(), &address));
    // SAFETY: `server` is an open, bound stream socket.
    require!(unsafe { libc::listen(server.as_raw_fd(), 1) } == 0);
    server
}

/// A close-on-exec, non-blocking pipe as `(read, write)`.
fn heartbeat_pipe() -> (OwnedFd, OwnedFd) {
    let mut ends = [-1; 2];
    // SAFETY: `ends` is a writable array of two descriptors.
    require!(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } == 0);
    // SAFETY: pipe2 succeeded, so both descriptors are open and unowned.
    unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) }
}

/// The forked worker: the receiver socket becomes stdin and stdout.
fn worker(parent: libc::pid_t, receiver: OwnedFd, heartbeat: OwnedFd) -> ! {
    // SAFETY: plain process and descriptor calls in the single-threaded
    // child; `receiver` is open and 0/1 are valid dup2 targets.
    unsafe {
        require!(
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == 0 && libc::getppid() == parent
        );
        let flags = libc::fcntl(receiver.as_raw_fd(), libc::F_GETFL);
        require!(flags >= 0);
        require!(
            libc::fcntl(
                receiver.as_raw_fd(),
                libc::F_SETFL,
                flags | libc::O_NONBLOCK
            ) == 0
        );
        require!(
            libc::dup2(receiver.as_raw_fd(), libc::STDIN_FILENO) >= 0
                && libc::dup2(receiver.as_raw_fd(), libc::STDOUT_FILENO) >= 0
        );
    }
    drop(receiver);
    let mut pipeline = Pipeline::open(false, false);
    let result = live_main(&mut pipeline, Some(heartbeat.as_fd()));
    pipeline.close();
    // SAFETY: ends the child without running the parent's exit handlers.
    unsafe { libc::_exit(result) }
}

/// Serves receivers until a worker fails; then returns 1 so the display
/// generation is restarted.
pub fn live_listen() -> i32 {
    let server = bind_server();
    let health = watch::health_open(HEALTH_PATH);
    require!(health.is_some());
    let Some(health) = health else { return 1 };
    loop {
        let mut listeners = [&server, &health].map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: `listeners` is a live array of two pollfds.
        let ready = unsafe { libc::poll(listeners.as_mut_ptr(), 2, -1) };
        if ready < 0 && errno() == libc::EINTR {
            continue;
        }
        require!(ready >= 0);
        if listeners[1].revents & libc::POLLIN != 0 {
            watch::health_reply(health.as_fd(), true);
        }
        if listeners[0].revents & libc::POLLIN == 0 {
            continue;
        }
        let receiver = watch::accept(server.as_fd(), 0);
        if receiver.is_none() && errno() == libc::EINTR {
            continue;
        }
        require!(receiver.is_some());
        let Some(receiver) = receiver else { continue };
        if !watch::peer_is_self(receiver.as_fd()) {
            continue;
        }
        let (beat_read, beat_write) = heartbeat_pipe();
        // SAFETY: this process is single-threaded here, so the child may
        // keep running arbitrary code after fork.
        let (parent, child) = unsafe { (libc::getpid(), libc::fork()) };
        require!(child >= 0);
        if child == 0 {
            drop((server, health, beat_read));
            worker(parent, receiver, beat_write);
        }
        drop((receiver, beat_write));
        if watch::supervise(
            child,
            beat_read.as_fd(),
            health.as_fd(),
            PROGRESS_DEADLINE_MS,
        ) != 0
        {
            return 1;
        }
    }
}
