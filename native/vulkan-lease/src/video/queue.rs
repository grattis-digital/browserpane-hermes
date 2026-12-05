// SPDX-License-Identifier: AGPL-3.0-only
//! One-frame-in, one-access-unit-out encode with a hard 500 ms deadline.

use std::os::fd::{AsFd, AsRawFd};

use bpane_gpu_clients::clock::now_ms;

use super::codec::errno;
use super::v4l2::{self, Argument};
use super::{VIDEO_MAX_BYTES, VideoCodec};

/// Whether the Annex B stream contains a coded slice (NAL type 1 or 5).
pub(super) fn has_slice(bytes: &[u8]) -> bool {
    bytes
        .windows(4)
        .any(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && matches!(w[3] & 31, 1 | 5))
}

fn retry() -> bool {
    matches!(errno(), libc::EAGAIN | libc::EINTR)
}

impl VideoCodec {
    fn queue_input(&self, pts_us: u64) -> bool {
        let mut plane = v4l2::Plane::zeroed();
        (plane.bytesused, plane.length) = (self.input_bytes, self.allocation_bytes);
        let mut buffer = v4l2::Buffer::zeroed();
        (buffer.kind, buffer.memory) = (v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE, v4l2::MEMORY_MMAP);
        (buffer.length, buffer.field) = (1, v4l2::FIELD_NONE);
        buffer.timestamp.tv_sec = (pts_us / 1_000_000) as libc::time_t;
        buffer.timestamp.tv_usec = (pts_us % 1_000_000) as libc::suseconds_t;
        buffer.planes = &raw mut plane;
        // SAFETY: QBUF reads the buffer and the one plane it points to.
        unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_QBUF, &mut buffer) }
    }

    /// Dequeues one buffer of `kind` into `plane`; `None` if the ioctl failed.
    fn dequeue(&self, kind: u32, plane: &mut v4l2::Plane) -> Option<v4l2::Buffer> {
        *plane = v4l2::Plane::zeroed();
        let mut buffer = v4l2::Buffer::zeroed();
        (buffer.kind, buffer.memory, buffer.length) = (kind, v4l2::MEMORY_MMAP, 1);
        buffer.planes = std::ptr::from_mut(plane);
        // SAFETY: DQBUF fills the buffer and the one plane it points to.
        unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_DQBUF, &mut buffer) }.then_some(buffer)
    }

    /// Appends one dequeued compressed buffer and hands it back to the driver.
    fn take_output(&mut self, mut buffer: v4l2::Buffer, plane: &mut v4l2::Plane) -> bool {
        let index = buffer.index as usize;
        let (used, offset) = (plane.bytesused as usize, plane.data_offset as usize);
        if index >= self.compressed.len()
            || buffer.length != 1
            || buffer.flags & v4l2::BUF_FLAG_ERROR != 0
        {
            return false;
        }
        let room = VIDEO_MAX_BYTES - self.access_unit.len();
        if used > self.compressed[index].len() || offset > used || used - offset > room {
            return false;
        }
        self.access_unit
            .extend_from_slice(self.compressed[index].bytes(offset, used - offset));
        (plane.bytesused, plane.data_offset) = (0, 0);
        buffer.planes = std::ptr::from_mut(plane);
        // SAFETY: QBUF reads the buffer and the one plane it points to.
        unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_QBUF, &mut buffer) }
    }

    /// Encodes the frame already converted into the exported input buffer.
    ///
    /// Returns `false` on any driver error or when no complete access unit
    /// arrives within 500 ms; the caller then falls back to lossless tiles.
    pub fn encode(&mut self, pts_us: u64) -> bool {
        if !self.queue_input(pts_us) {
            return false;
        }
        self.access_unit.clear();
        let (mut input_done, mut frame_done) = (false, false);
        let deadline = now_ms() + 500.0;
        let mut plane = v4l2::Plane::zeroed();
        while !input_done || !frame_done {
            let wait = (deadline - now_ms()) as i32;
            if wait <= 0 {
                return false;
            }
            // Wait for compressed output, not general output-queue writability:
            // spare input buffers must not turn encoder waits into a CPU spin.
            let events = if frame_done {
                libc::POLLOUT
            } else {
                libc::POLLIN
            };
            let mut poll = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events,
                revents: 0,
            };
            // SAFETY: `poll` is one live, writable pollfd.
            let status = unsafe { libc::poll(&raw mut poll, 1, wait) };
            if status < 0 && errno() == libc::EINTR {
                continue;
            }
            if status <= 0 || poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return false;
            }
            if !input_done {
                match self.dequeue(v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE, &mut plane) {
                    Some(buffer)
                        if buffer.index != 0 || buffer.flags & v4l2::BUF_FLAG_ERROR != 0 =>
                    {
                        return false;
                    }
                    Some(_) => input_done = true,
                    None if !retry() => return false,
                    None => {}
                }
            }
            let Some(buffer) = self.dequeue(v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE, &mut plane) else {
                if retry() {
                    continue;
                }
                return false;
            };
            if !self.take_output(buffer, &mut plane) {
                return false;
            }
            frame_done = has_slice(&self.access_unit);
        }
        true
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
