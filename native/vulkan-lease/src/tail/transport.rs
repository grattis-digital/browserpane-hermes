// SPDX-License-Identifier: AGPL-3.0-only
//! Loopback stream transport of one packet, for the synthetic evidence run.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use bpane_gpu_clients::clock::now_ms;

use crate::require;

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn stream_pair() -> (OwnedFd, OwnedFd) {
    let mut sockets = [-1; 2];
    let kind = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
    // SAFETY: `sockets` is a writable array of two descriptors.
    let status = unsafe { libc::socketpair(libc::AF_UNIX, kind, 0, sockets.as_mut_ptr()) };
    require!(status == 0);
    // SAFETY: socketpair succeeded, so both descriptors are open and owned
    // exclusively by this function's return value.
    unsafe {
        (
            OwnedFd::from_raw_fd(sockets[0]),
            OwnedFd::from_raw_fd(sockets[1]),
        )
    }
}

/// Sends `bytes` through a stream socket pair and returns what was received
/// with the elapsed milliseconds.
pub fn tail_transport(bytes: &[u8]) -> (Vec<u8>, f64) {
    let (sender, receiver) = stream_pair();
    let mut received = vec![0u8; bytes.len()];
    let (mut sent, mut read) = (0usize, 0usize);
    let start = now_ms();
    while read < bytes.len() {
        if sent < bytes.len() {
            let remaining = (bytes.len() - sent).min(65536);
            let flags = libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL;
            // Directly from the final mapped GPU buffer. No CPU repacking or
            // encoder, and no extra user-space sender-side memcpy.
            // SAFETY: `bytes[sent..sent + remaining]` is readable for the call.
            let n = unsafe {
                libc::send(
                    sender.as_raw_fd(),
                    bytes[sent..].as_ptr().cast(),
                    remaining,
                    flags,
                )
            };
            require!(n > 0 || errno() == libc::EAGAIN || errno() == libc::EINTR);
            sent += n.max(0) as usize;
        }
        if read < sent {
            let space = &mut received[read..sent];
            // SAFETY: `space` is writable for its whole length during the call.
            let n = unsafe {
                libc::recv(
                    receiver.as_raw_fd(),
                    space.as_mut_ptr().cast(),
                    space.len(),
                    0,
                )
            };
            require!(n > 0 || errno() == libc::EINTR);
            read += n.max(0) as usize;
        }
    }
    require!(sent == bytes.len());
    let elapsed = now_ms() - start;
    (received, elapsed)
}
