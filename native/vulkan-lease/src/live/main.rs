// SPDX-License-Identifier: AGPL-3.0-only
//! The worker's event loop: damage, receiver commands, ACK timeout, capture.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::Arc;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::xcb_damage::{DamageWatch, poll_event_code};

use super::io::{errno, live_read};
use super::video::{HINT_LIFETIME_MS, video_start};
use super::watch::pulse;
use super::{Live, LiveImage, VideoShared, locked};
use crate::pipeline::Pipeline;
use crate::tail::Tail;
use crate::video::VideoRect;
use crate::{require, require_some};

/// Minimum spacing between captures.
const CAPTURE_SPACING_MS: f64 = 16.0;
/// A packet unacknowledged for this long parks the sender.
const ACK_TIMEOUT_MS: f64 = 5000.0;

/// A non-zero random stream identifier.
fn random_epoch() -> u64 {
    let mut epoch = 0u64;
    // SAFETY: getrandom writes at most eight bytes into `epoch`.
    let filled = unsafe { libc::getrandom((&raw mut epoch).cast(), 8, 0) };
    require!(filled == 8 && epoch != 0);
    epoch
}

/// Whether `BPANE_GPU_VIDEO` enables the hardware video region.
fn video_enabled() -> bool {
    let video = std::env::var_os("BPANE_GPU_VIDEO");
    require!(
        video
            .as_ref()
            .is_none_or(|value| value == "0" || value == "1")
    );
    video.is_some_and(|value| value == "1")
}

/// Polls descriptors; an interrupted call counts as "nothing ready".
fn poll(fds: &mut [libc::pollfd], timeout_ms: i32) -> i32 {
    // SAFETY: `fds` is a live, writable slice of pollfds.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
    require!(ready >= 0 || errno() == libc::EINTR);
    ready
}

fn readable(fd: i32) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

impl<'p> Live<'p> {
    fn open(pipeline: &'p Pipeline) -> Self {
        let video_enabled = video_enabled();
        let epoch = random_epoch();
        let tail = Tail::open(pipeline);
        let x = Arc::new(LeaseConnection::connect());
        let shared = Arc::new(VideoShared::default());
        let worker = if video_enabled {
            video_start(&x, &shared)
        } else {
            None
        };
        let root = require_some!(x.screen().map(|screen| screen.root()));
        let damage = require_some!(DamageWatch::create(x.xcb(), root).ok());
        Self {
            pipeline,
            tail,
            x,
            damage,
            acknowledged: LiveImage::default(),
            current: LiveImage::default(),
            epoch,
            dirty: true,
            parked: false,
            sent_at: 0.0,
            captured_at: 0.0,
            frames: 0,
            resets: 0,
            shared,
            worker,
            desired_video: VideoRect::default(),
            active_video: VideoRect::default(),
            video_width: 0,
            video_height: 0,
            video_hint_at: 0.0,
            video_enabled,
        }
    }

    /// Drains X events; any X error is fatal, damage marks the screen dirty.
    fn drain_events(&mut self) {
        require!(self.x.xcb().has_error().is_ok());
        let damage_event = self.damage.event_code();
        while let Some(code) = poll_event_code(self.x.xcb()) {
            require!(code != 0);
            if code == damage_event {
                self.dirty = true;
            }
        }
    }

    /// One loop iteration; `false` when the receiver closed the stream.
    fn turn(&mut self) -> bool {
        self.drain_events();
        if poll(&mut [readable(libc::STDIN_FILENO)], 0) > 0 {
            let Some(command) = live_read() else {
                return false;
            };
            require!(self.command(&command));
        }
        let now = now_ms();
        let video_failed = locked(&self.shared.control).failed;
        if self.active_video.w != 0 && (video_failed || now - self.video_hint_at > HINT_LIFETIME_MS)
        {
            self.dirty = true;
        }
        if self.tail.pending() && now - self.sent_at > ACK_TIMEOUT_MS {
            // No receiver: release leases and park until an explicit join/reset.
            self.reset();
            self.parked = true;
            eprintln!("GPU tail: ACK timeout; parked until refresh");
        }
        let idle = !self.parked && !self.tail.pending() && self.dirty;
        if idle && now - self.captured_at >= CAPTURE_SPACING_MS {
            self.capture();
            return true;
        }
        let display = self.x.xcb().as_raw_fd();
        poll(
            &mut [readable(libc::STDIN_FILENO), readable(display)],
            if idle { 1 } else { 50 },
        );
        true
    }
}

/// Runs the live consumer on stdin/stdout until the receiver disconnects.
///
/// `heartbeat` is the supervisor's pipe, absent for a standalone `--serve`.
pub fn live_main(pipeline: &mut Pipeline, heartbeat: Option<BorrowedFd<'_>>) -> i32 {
    let mut last_pulse = 0.0;
    require!(pulse(heartbeat, &mut last_pulse));
    require!(!pipeline.software);
    pipeline.live = true;
    let pipeline = &*pipeline;
    let mut live = Live::open(pipeline);
    eprintln!("GPU tail live: V3DV leases, bounded ACK pipeline, no CPU image capture");
    loop {
        // Progress, not pixel changes: static screens and parked ACKs are healthy.
        require!(pulse(heartbeat, &mut last_pulse));
        if !live.turn() {
            break;
        }
    }
    live.reset();
    let video = live.video_join();
    let Live {
        tail,
        x,
        damage,
        frames,
        resets,
        ..
    } = live;
    tail.close(pipeline);
    damage.destroy(x.xcb());
    drop(x);
    eprintln!(
        "GPU tail stopped: frames={frames} resets={resets} videoFrames={} videoBytes={}",
        video.frames, video.bytes
    );
    0
}
