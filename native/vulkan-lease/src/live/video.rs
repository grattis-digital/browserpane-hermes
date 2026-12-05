// SPDX-License-Identifier: AGPL-3.0-only
//! Tile-thread side of the video region: hints, authorization and framing.

use std::sync::Arc;
use std::thread::JoinHandle;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::lease_wire::OP_QUERY;

use super::io::{Disconnected, live_write};
use super::video_worker::video_worker;
use super::{Live, VideoControl, VideoShared, VideoStats, locked};
use crate::require;
use crate::video::{VIDEO_MAX_BYTES, VideoRect, rect_equal, rect_valid};

/// A hint older than this no longer authorizes hardware video.
pub(super) const HINT_LIFETIME_MS: f64 = 700.0;

impl Live<'_> {
    /// Revokes the worker's authorization; in-flight frames are discarded.
    pub(super) fn video_stop(&mut self) {
        {
            let mut control = locked(&self.shared.control);
            control.authorized = false;
            control.revision += 1;
            self.shared.wake.notify_one();
        }
        self.active_video = VideoRect::default();
    }

    /// Applies a video-region hint command (0x10).
    pub(super) fn video_hint(&mut self, command: &[u8; 16]) -> bool {
        if command[14] != 0 || command[15] != 0 {
            return false;
        }
        let values: [u32; 6] = std::array::from_fn(|i| {
            u32::from(command[2 + 2 * i]) | (u32::from(command[3 + 2 * i]) << 8)
        });
        let rect = VideoRect {
            x: values[0],
            y: values[1],
            w: values[2],
            h: values[3],
        };
        let (width, height) = (values[4], values[5]);
        if !rect_valid(rect, width, height) || width < 32 || height < 32 {
            return false;
        }
        let changed = !rect_equal(rect, self.desired_video)
            || self.video_width != width
            || self.video_height != height;
        if changed {
            self.dirty = true;
            self.video_stop();
        }
        (self.desired_video, self.video_width, self.video_height) = (rect, width, height);
        self.video_hint_at = now_ms();
        let mut control = locked(&self.shared.control);
        control.hint_at = self.video_hint_at;
        if changed {
            control.failed = false;
        }
        self.shared.wake.notify_one();
        true
    }

    /// The region to exclude from lossless tiles in a `width` x `height` frame.
    pub(super) fn video_select(&mut self, width: u32, height: u32) -> VideoRect {
        let failed = locked(&self.shared.control).failed;
        let mut wanted = self.desired_video;
        let usable = self.video_enabled
            && !failed
            && now_ms() - self.video_hint_at <= HINT_LIFETIME_MS
            && (self.video_width, self.video_height) == (width, height)
            && rect_valid(wanted, width, height);
        if !usable {
            wanted = VideoRect::default();
        }
        if !rect_equal(wanted, self.active_video) {
            self.video_stop();
        }
        self.active_video = wanted;
        wanted
    }

    /// Authorizes the worker once the receiver has applied the exclusion.
    pub(super) fn video_ack(&mut self) {
        let (width, height) = self.tail.size();
        let rect = self.video_select(width, height);
        if rect.w == 0 || !rect_equal(rect, self.tail.acked_video()) {
            return;
        }
        let generation = self
            .acknowledged
            .lease
            .as_ref()
            .map_or(0, |lease| lease.wire.generation);
        let mut control = locked(&self.shared.control);
        (control.rect, control.width, control.height) = (rect, width, height);
        control.generation = generation;
        control.authorized = true;
        self.shared.wake.notify_one();
    }

    /// Stops and joins the worker, returning its counters.
    pub(super) fn video_join(&mut self) -> VideoStats {
        {
            let mut control = locked(&self.shared.control);
            control.stop = true;
            self.shared.wake.notify_one();
        }
        let Some(worker) = self.worker.take() else {
            return VideoStats::default();
        };
        let stats = worker.join();
        require!(stats.is_ok());
        stats.unwrap_or_default()
    }
}

/// Starts the worker thread; the driver must support a third lease holder.
pub(super) fn video_start(
    x: &Arc<LeaseConnection>,
    shared: &Arc<VideoShared>,
) -> Option<JoinHandle<VideoStats>> {
    let query = x.request(OP_QUERY, None, 16);
    require!(query.reserved[0] >= 3);
    let (x, shared) = (x.clone(), shared.clone());
    let worker = std::thread::Builder::new().spawn(move || video_worker(&x, &shared));
    require!(worker.is_ok());
    worker.ok()
}

/// The 29-byte header of one version-2 video frame.
pub(super) fn video_header(size: usize, frame: VideoControl, pts: u64) -> [u8; 29] {
    // Version 2 explicitly permits multiple AUs between complete tile batches.
    let mut header = [0u8; 29];
    (header[0], header[5]) = (0x80, 2);
    header[1..5].copy_from_slice(&(24 + size as u32).to_le_bytes());
    let values = [
        frame.rect.x,
        frame.rect.y,
        frame.rect.w,
        frame.rect.h,
        frame.width,
        frame.height,
    ];
    for (index, value) in values.iter().enumerate() {
        header[7 + 2 * index..][..2].copy_from_slice(&(*value as u16).to_le_bytes());
    }
    header[19..27].copy_from_slice(&pts.to_le_bytes());
    header
}

/// Writes one access unit; the caller holds the output lock.
pub(super) fn video_write(
    access_unit: &[u8],
    frame: VideoControl,
    pts: u64,
) -> Result<(), Disconnected> {
    require!(!access_unit.is_empty() && access_unit.len() <= VIDEO_MAX_BYTES);
    live_write(&video_header(access_unit.len(), frame, pts))?;
    live_write(access_unit)
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
