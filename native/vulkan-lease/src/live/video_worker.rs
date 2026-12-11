// SPDX-License-Identifier: AGPL-3.0-only
//! The one video worker thread: lease, GPU NV12 conversion, hardware encode.
//!
//! Only this thread owns these Vulkan/V4L2 objects. No queue, command buffer,
//! mutable image, or encoder input is shared with the tile processor.

use std::time::Duration;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::lease_wire::STATUS_OK;

use super::video::{HINT_LIFETIME_MS, video_write};
use super::{VideoControl, VideoShared, VideoStats, locked};
use crate::pipeline::Pipeline;
use crate::video::{VideoCodec, VideoGpu, VideoParams};

const FRAME_INTERVAL_MS: f64 = 1000.0 / 30.0;
const IDLE_WAIT_MS: f64 = 100.0;

#[derive(Default)]
struct Encoder {
    pipeline: Option<Pipeline>,
    codec: Option<VideoCodec>,
    gpu: Option<VideoGpu>,
    revision: u64,
}

impl Encoder {
    fn close(&mut self) {
        if let (Some(gpu), Some(pipeline)) = (self.gpu.take(), &self.pipeline) {
            gpu.close(pipeline);
        }
        self.codec = None;
        if let Some(pipeline) = self.pipeline.take() {
            pipeline.close();
        }
        self.revision = 0;
    }

    /// (Re)opens the context, encoder and conversion program for `frame`.
    fn open(&mut self, frame: VideoControl) -> bool {
        self.close();
        let pipeline = self.pipeline.insert(Pipeline::open_video());
        let path = std::env::var("BPANE_GPU_VIDEO_DEVICE")
            .unwrap_or_else(|_| "/dev/bpane-video-encode".into());
        self.codec = VideoCodec::open(&path, frame.rect.w, frame.rect.h);
        let Some(codec) = &self.codec else {
            return false;
        };
        self.gpu = VideoGpu::open(pipeline, codec.input_bytes, codec.dma_fd());
        if self.gpu.is_none() {
            return false;
        }
        self.revision = frame.revision;
        true
    }
}

fn eligible(control: VideoControl, now: f64) -> bool {
    control.authorized
        && !control.failed
        && !control.stop
        && control.rect.w != 0
        && now - control.hint_at <= HINT_LIFETIME_MS
}

/// Blocks until a frame is due at `deadline` or the worker must stop.
fn next_frame(shared: &VideoShared, deadline: f64) -> VideoControl {
    let mut control = locked(&shared.control);
    loop {
        let now = now_ms();
        let ready = eligible(*control, now);
        if control.stop || (ready && now >= deadline) {
            // From here until `video_worker` clears it, this thread may make
            // round trips on the X connection it shares with the tile thread.
            control.leasing = !control.stop;
            return *control;
        }
        let delay = if ready { deadline - now } else { IDLE_WAIT_MS };
        let delay = Duration::from_secs_f64(delay.max(0.0) / 1000.0);
        control = shared
            .wake
            .wait_timeout(control, delay)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
}

struct Worker<'a> {
    x: &'a LeaseConnection,
    shared: &'a VideoShared,
    encoder: Encoder,
    stats: VideoStats,
}

impl Worker<'_> {
    fn encode(&mut self, frame: VideoControl, pts: u64) -> bool {
        let opened = self.encoder.pipeline.is_some() && self.encoder.gpu.is_some();
        if !opened || self.encoder.revision != frame.revision {
            self.stats.opens += 1;
            if !self.encoder.open(frame) {
                return false;
            }
        }
        let Encoder {
            pipeline: Some(pipeline),
            codec: Some(codec),
            gpu: Some(gpu),
            ..
        } = &mut self.encoder
        else {
            return false;
        };
        let start = now_ms();
        // Same XCB connection preserves the driver's single capture owner. Main
        // holds at most two leases; this worker holds one until GPU completion.
        let mut lease = self.x.acquire(STATUS_OK);
        let wire = lease.wire;
        if (wire.width, wire.height, wire.generation)
            != (frame.width, frame.height, frame.generation)
        {
            self.x.release(&mut lease);
            self.stats.discarded += 1;
            return true;
        }
        let mut image = pipeline.image_import(&lease);
        let acquired = now_ms();
        let params = VideoParams {
            rect: frame.rect,
            stride: codec.stride,
            rows: codec.rows,
        };
        let mut ok = gpu.convert(pipeline, &mut image, params);
        let converted = now_ms();
        pipeline.image_destroy(&mut image);
        self.x.release(&mut lease);
        // Release the raw snapshot before encoding/writing. Only compressed bytes
        // cross to the CPU, with one AU in flight and no catch-up frame backlog.
        ok = ok && codec.encode(pts);
        let encoded = now_ms();
        self.stats.capture_ms += acquired - start;
        self.stats.convert_ms += converted - acquired;
        self.stats.encode_ms += encoded - converted;
        if !ok {
            return false;
        }
        {
            let mut control = locked(&self.shared.control);
            if eligible(*control, now_ms()) && control.revision == frame.revision {
                // Lock order is control -> output. Tile writes never take control
                // while holding output. Revocation cannot overtake an accepted old AU.
                let _output = locked(&self.shared.output);
                if video_write(codec.access_unit(), frame, pts).is_ok() {
                    self.stats.frames += 1;
                    self.stats.bytes += codec.access_unit().len() as u64;
                } else {
                    // The receiver is gone: a normal session end, not an encoder
                    // failure. The tile thread sees the flag and shuts down.
                    control.stop = true;
                }
            } else {
                self.stats.discarded += 1;
            }
        }
        self.stats.write_ms += now_ms() - encoded;
        true
    }
}

/// Body of the video worker thread; returns its counters when stopped.
pub(super) fn video_worker(x: &LeaseConnection, shared: &VideoShared) -> VideoStats {
    let mut worker = Worker {
        x,
        shared,
        encoder: Encoder::default(),
        stats: VideoStats::default(),
    };
    let mut deadline = 0.0;
    loop {
        let frame = next_frame(shared, deadline);
        if frame.stop {
            break;
        }
        let start = now_ms();
        let encoded = worker.encode(frame, (start * 1000.0) as u64);
        if !encoded {
            worker.encoder.close();
            worker.stats.failures += 1;
        }
        {
            let mut control = locked(&shared.control);
            control.leasing = false;
            if !encoded && control.revision == frame.revision {
                control.failed = true;
            }
        }
        if !encoded {
            eprintln!(
                "GPU video: hardware encoder failed; repairing with lossless tiles, no CPU encoding"
            );
        }
        deadline = (start + FRAME_INTERVAL_MS).max(now_ms());
    }
    worker.encoder.close();
    let stats = worker.stats;
    eprintln!(
        "GPU video independent: frames={} discarded={} bytes={} captureMs={:.3} convertMs={:.3} encodeMs={:.3} writeMs={:.3}",
        stats.frames,
        stats.discarded,
        stats.bytes,
        stats.capture_ms,
        stats.convert_ms,
        stats.encode_ms,
        stats.write_ms
    );
    stats
}

#[cfg(test)]
#[path = "video_worker_tests.rs"]
mod tests;
