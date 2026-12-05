// SPDX-License-Identifier: AGPL-3.0-only
//! Deadline-bounded framing on the worker's stdin/stdout stream socket.

use bpane_gpu_clients::clock::now_ms;

use crate::require;

pub(super) fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn interrupted() -> bool {
    matches!(errno(), libc::EINTR | libc::EAGAIN)
}

/// Polls one descriptor; `None` when interrupted by a signal.
fn wait(fd: i32, events: i16, timeout_ms: i32) -> Option<(i32, i16)> {
    let mut poll = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: `poll` is one live, writable pollfd.
    let ready = unsafe { libc::poll(&raw mut poll, 1, timeout_ms) };
    (ready >= 0 || errno() != libc::EINTR).then_some((ready, poll.revents))
}

/// Little-endian `u32` at the start of `bytes`.
pub fn live_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Little-endian `u64` at the start of `bytes`.
pub fn live_u64(bytes: &[u8]) -> u64 {
    u64::from(live_u32(bytes)) | (u64::from(live_u32(&bytes[4..])) << 32)
}

/// Writes all of `bytes` to stdout within five seconds, or exits.
pub fn live_write(mut bytes: &[u8]) {
    let end = now_ms() + 5000.0;
    while !bytes.is_empty() {
        let remaining = (end - now_ms()) as i32;
        require!(remaining > 0);
        let Some((ready, revents)) = wait(libc::STDOUT_FILENO, libc::POLLOUT, remaining) else {
            continue;
        };
        require!(ready > 0 && revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0);
        let chunk = &bytes[..bytes.len().min(4096)];
        // SAFETY: `chunk` is readable for its whole length during the call.
        let written =
            unsafe { libc::write(libc::STDOUT_FILENO, chunk.as_ptr().cast(), chunk.len()) };
        if written < 0 && interrupted() {
            continue;
        }
        require!(written > 0);
        bytes = &bytes[written as usize..];
    }
}

/// Reads one 16-byte command from stdin within one second.
///
/// Returns `None` on a clean end of stream before the first byte.
pub fn live_read() -> Option<[u8; 16]> {
    let mut command = [0u8; 16];
    let mut at = 0usize;
    let end = now_ms() + 1000.0;
    while at < 16 {
        let remaining = (end - now_ms()) as i32;
        require!(remaining > 0);
        let Some((ready, _)) = wait(libc::STDIN_FILENO, libc::POLLIN, remaining) else {
            continue;
        };
        require!(ready > 0);
        let space = &mut command[at..];
        // SAFETY: `space` is writable for its whole length during the call.
        let n = unsafe { libc::read(libc::STDIN_FILENO, space.as_mut_ptr().cast(), space.len()) };
        if n < 0 && interrupted() {
            continue;
        }
        if n == 0 {
            require!(at == 0);
            return None;
        }
        require!(n > 0);
        at += n as usize;
    }
    Some(command)
}

/// The 19-byte frame that opens tile batch `serial` of stream `epoch`.
pub(super) fn begin_frame(epoch: u64, serial: u32) -> [u8; 19] {
    let mut frame = [0u8; 19];
    frame[..7].copy_from_slice(&[11, 14, 0, 0, 0, 0x0d, 1]);
    frame[7..15].copy_from_slice(&epoch.to_le_bytes());
    frame[15..].copy_from_slice(&serial.to_le_bytes());
    frame
}

/// Writes the batch-begin frame.
pub fn live_begin(epoch: u64, serial: u32) {
    live_write(&begin_frame(epoch, serial));
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
