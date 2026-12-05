// SPDX-License-Identifier: AGPL-3.0-only
//! Deadline-bounded framing on the worker's stdin/stdout stream socket.

use bpane_gpu_clients::clock::now_ms;

use crate::macros::check_failed;

pub(super) fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// The receiver closed or reset the stream: the normal end of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disconnected;

/// Why a transfer on the receiver stream did not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamError {
    /// The receiver closed or reset the stream.
    Disconnected,
    /// The receiver stayed connected but the deadline passed.
    Stalled,
    /// Any other descriptor failure, with its `errno`.
    Failed(i32),
}

const WRITE_DEADLINE_MS: f64 = 5000.0;
const READ_DEADLINE_MS: f64 = 1000.0;

/// Whether `error` is how a stream socket reports that its peer is gone.
fn peer_gone(error: i32) -> bool {
    matches!(error, libc::EPIPE | libc::ECONNRESET)
}

/// Polls one descriptor until the deadline `end`.
///
/// Returns the reported events, or `None` when interrupted by a signal.
fn wait(fd: i32, events: i16, end: f64) -> Result<Option<i16>, StreamError> {
    let remaining = (end - now_ms()) as i32;
    if remaining <= 0 {
        return Err(StreamError::Stalled);
    }
    let mut poll = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: `poll` is one live, writable pollfd.
    let ready = unsafe { libc::poll(&raw mut poll, 1, remaining) };
    match ready {
        1.. => Ok(Some(poll.revents)),
        0 => Err(StreamError::Stalled),
        _ => match errno() {
            libc::EINTR => Ok(None),
            error => Err(StreamError::Failed(error)),
        },
    }
}

/// Little-endian `u32` at the start of `bytes`.
pub fn live_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Little-endian `u64` at the start of `bytes`.
pub fn live_u64(bytes: &[u8]) -> u64 {
    u64::from(live_u32(bytes)) | (u64::from(live_u32(&bytes[4..])) << 32)
}

/// Writes all of `bytes` to the stream socket `fd` within `deadline_ms`.
///
/// Each attempt hands the kernel the whole remainder and waits only when the
/// socket buffer is full. `MSG_DONTWAIT` and `MSG_NOSIGNAL` make that hold
/// whatever the descriptor's flags and the process's `SIGPIPE` action are.
pub(super) fn write_all(fd: i32, mut bytes: &[u8], deadline_ms: f64) -> Result<(), StreamError> {
    let end = now_ms() + deadline_ms;
    let flags = libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL;
    while !bytes.is_empty() {
        // The deadline bounds the whole write, also against a slow reader.
        if (end - now_ms()) as i32 <= 0 {
            return Err(StreamError::Stalled);
        }
        // SAFETY: `bytes` is readable for its whole length during the call.
        let sent = unsafe { libc::send(fd, bytes.as_ptr().cast(), bytes.len(), flags) };
        if sent > 0 {
            bytes = &bytes[sent as usize..];
            continue;
        }
        match if sent < 0 { errno() } else { 0 } {
            libc::EINTR => continue,
            libc::EAGAIN => {}
            error if peer_gone(error) => return Err(StreamError::Disconnected),
            error => return Err(StreamError::Failed(error)),
        }
        let Some(revents) = wait(fd, libc::POLLOUT, end)? else {
            continue;
        };
        if revents & libc::POLLNVAL != 0 {
            return Err(StreamError::Failed(libc::EBADF));
        }
        if revents & (libc::POLLERR | libc::POLLHUP) != 0 {
            return Err(StreamError::Disconnected);
        }
    }
    Ok(())
}

/// Reads one 16-byte command from `fd` within `deadline_ms`.
///
/// `Ok(None)` is the end of the stream: an orderly close, or a reset because
/// the receiver closed without reading everything it was sent. A command cut
/// short by either is dropped with the session it belonged to.
pub(super) fn read_command(fd: i32, deadline_ms: f64) -> Result<Option<[u8; 16]>, StreamError> {
    let mut command = [0u8; 16];
    let mut at = 0usize;
    let end = now_ms() + deadline_ms;
    while at < 16 {
        if wait(fd, libc::POLLIN, end)?.is_none() {
            continue;
        }
        let space = &mut command[at..];
        // SAFETY: `space` is writable for its whole length during the call.
        let n = unsafe { libc::read(fd, space.as_mut_ptr().cast(), space.len()) };
        match n {
            1.. => at += n as usize,
            0 => return Ok(None),
            _ => match errno() {
                libc::EINTR | libc::EAGAIN => {}
                error if peer_gone(error) => return Ok(None),
                error => return Err(StreamError::Failed(error)),
            },
        }
    }
    Ok(Some(command))
}

/// Passes a disconnect on to the caller; a stalled or failed stream exits.
fn settle<T>(result: Result<T, StreamError>) -> Result<T, Disconnected> {
    match result {
        Ok(value) => Ok(value),
        Err(StreamError::Disconnected) => Err(Disconnected),
        Err(error) => check_failed(&format!("receiver stream: {error:?}"), file!(), line!()),
    }
}

/// Writes all of `bytes` to stdout, a stream socket, within five seconds.
///
/// # Errors
///
/// [`Disconnected`] when the receiver has closed or reset the stream. A
/// receiver that stays connected without draining the stream until the
/// deadline, and any other failure, exits the process with status 1.
pub fn live_write(bytes: &[u8]) -> Result<(), Disconnected> {
    settle(write_all(libc::STDOUT_FILENO, bytes, WRITE_DEADLINE_MS))
}

/// Reads one 16-byte command from stdin within one second.
///
/// Returns `None` once the receiver has closed or reset the stream. A command
/// that stays incomplete for the whole deadline, and any other failure, exits
/// the process with status 1.
pub fn live_read() -> Option<[u8; 16]> {
    settle(read_command(libc::STDIN_FILENO, READ_DEADLINE_MS)).unwrap_or(None)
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
///
/// # Errors
///
/// [`Disconnected`], as for [`live_write`].
pub fn live_begin(epoch: u64, serial: u32) -> Result<(), Disconnected> {
    live_write(&begin_frame(epoch, serial))
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
