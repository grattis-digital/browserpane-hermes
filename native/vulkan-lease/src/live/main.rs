// SPDX-License-Identifier: AGPL-3.0-only
//! The worker's event loop: damage, receiver commands, ACK timeout, capture.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::Arc;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::xcb_damage::{DamageWatch, poll_event_code, queued_event_code};

use super::flight::Flight;
use super::io::{errno, live_read};
use super::park::{Event, Outage};
use super::video::{HINT_LIFETIME_MS, video_start};
use super::warm::Warm;
use super::watch::pulse;
use super::{Live, LiveImage, VideoShared, locked};
use crate::pipeline::Pipeline;
use crate::tail::{Tail, Variant};
use crate::video::VideoRect;
use crate::{require, require_some};

/// Minimum spacing between captures.
const CAPTURE_SPACING_MS: f64 = 16.0;
/// Longest spacing between tile captures while a video region is steady.
const VIDEO_SPACING_MAX_MS: u32 = 1000;
/// Sleep while the video worker may read the shared X connection.
const SHARED_POLL_MS: i32 = 4;
/// Sleep with nothing to do: only a descriptor or this timeout wakes the loop.
const IDLE_POLL_MS: i32 = 50;

/// How long one loop iteration may sleep in `poll`.
///
/// A capture that only waits for its spacing sleeps for what is left of it,
/// `spacing_left_ms`, in one piece: the change is already noted, so no event
/// can be missed, and a receiver command still ends the sleep early.
///
/// Otherwise the video worker's round trips can move a `DamageNotify` from
/// the socket into libxcb's queue at any moment, where `poll` cannot see it;
/// the short bound is then what notices it. Without the worker the queue is
/// drained right before sleeping, so the full interval is safe.
fn poll_timeout_ms(spacing_left_ms: Option<f64>, worker_on_connection: bool) -> i32 {
    if let Some(left) = spacing_left_ms {
        // NaN and anything below one millisecond become the shortest sleep.
        (left.ceil() as i32).clamp(1, CAPTURE_SPACING_MS as i32)
    } else if worker_on_connection {
        SHARED_POLL_MS
    } else {
        IDLE_POLL_MS
    }
}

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

/// The stage list named by `BPANE_GPU_TAIL_VARIANT`; the default when unset.
/// An unknown name is a configuration error, not a silent fallback.
fn tail_variant() -> Variant {
    match std::env::var_os("BPANE_GPU_TAIL_VARIANT") {
        None => Variant::default(),
        Some(name) => require_some!(name.to_str().and_then(Variant::parse)),
    }
}

/// The window named by `BPANE_GPU_KEEP_WARM_MS`; off when unset. A value
/// that is not a plain number of milliseconds is a configuration error.
fn keep_warm() -> Warm {
    let value = std::env::var_os("BPANE_GPU_KEEP_WARM_MS");
    let text = value.as_ref().map(|value| value.to_str().unwrap_or("?"));
    require_some!(Warm::parse(text))
}

/// The acknowledgement window named by `BPANE_GPU_ACK_WINDOW`; one when unset.
/// Any other value than a supported size is a configuration error.
fn ack_window() -> usize {
    match std::env::var_os("BPANE_GPU_ACK_WINDOW") {
        None => 1,
        Some(value) => require_some!(value.to_str().and_then(Flight::parse_window)),
    }
}

/// Whether a `BPANE_GPU_TILE_HISTORY` value turns the tile history on;
/// `None` for anything but the two supported values. Unset is off.
fn parse_tile_history(value: Option<&str>) -> Option<bool> {
    match value {
        None | Some("0") => Some(false),
        Some("1") => Some(true),
        Some(_) => None,
    }
}

/// The setting named by `BPANE_GPU_TILE_HISTORY`. Anything but `0` or `1` is
/// a configuration error.
fn tile_history() -> bool {
    let value = std::env::var_os("BPANE_GPU_TILE_HISTORY");
    let text = value.as_ref().map(|value| value.to_str().unwrap_or("?"));
    require_some!(parse_tile_history(text))
}

/// The spacing a `BPANE_GPU_VIDEO_TILE_SPACING_MS` value names: a plain whole
/// number of milliseconds from the ordinary spacing up to one second. Unset
/// is the ordinary spacing, which changes nothing.
fn parse_video_spacing(value: Option<&str>) -> Option<f64> {
    let Some(text) = value else {
        return Some(CAPTURE_SPACING_MS);
    };
    let plain = !text.is_empty()
        && text.len() <= 4
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && !text.starts_with('0');
    let value = text.parse::<u32>().ok().filter(|_| plain)?;
    let spacing = f64::from(value);
    (spacing >= CAPTURE_SPACING_MS && value <= VIDEO_SPACING_MAX_MS).then_some(spacing)
}

/// The spacing named by `BPANE_GPU_VIDEO_TILE_SPACING_MS`. Anything but a
/// supported number is a configuration error.
fn video_spacing() -> f64 {
    let value = std::env::var_os("BPANE_GPU_VIDEO_TILE_SPACING_MS");
    let text = value.as_ref().map(|value| value.to_str().unwrap_or("?"));
    require_some!(parse_video_spacing(text))
}

/// Minimum time between two tile captures.
///
/// While a hardware video region is steady the moving picture travels as
/// video, and what is left for tiles is the page around it; `video_spacing_ms`
/// then spaces those captures so that they leave the GPU to the producer and
/// the video conversion. A region that failed, lost its hint or was replaced
/// is not steady: its repair is captured at the ordinary spacing.
fn capture_spacing_ms(video_steady: bool, video_spacing_ms: f64) -> f64 {
    if video_steady {
        video_spacing_ms
    } else {
        CAPTURE_SPACING_MS
    }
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
        let tail = Tail::open(pipeline, tail_variant(), tile_history());
        let flight = Flight::new(ack_window());
        let stats = super::stats::LiveStats::new(flight.window(), tail.remembers());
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
            flight,
            epoch,
            dirty: true,
            dirty_at: now_ms(),
            outage: Outage::default(),
            captured_at: 0.0,
            frames: 0,
            unchanged: 0,
            resets: 0,
            stats,
            shared,
            worker,
            desired_video: VideoRect::default(),
            active_video: VideoRect::default(),
            video_width: 0,
            video_height: 0,
            video_hint_at: 0.0,
            video_enabled,
            video_spacing_ms: video_spacing(),
            video_refusal: None,
            gate: super::video_gate::VideoGate::from_env(),
        }
    }

    /// Any X error is fatal, damage marks the screen dirty.
    fn event(&mut self, code: u8) {
        require!(code != 0);
        if code == self.damage.event_code() {
            self.mark_dirty();
        }
    }

    /// Notes a change to capture; the first one since the last capture
    /// starts the clock for how long it waits.
    pub(super) fn mark_dirty(&mut self) {
        if !self.dirty {
            self.dirty_at = now_ms();
        }
        self.dirty = true;
    }

    /// Drains X events from the socket and libxcb's queue.
    fn drain_events(&mut self) {
        require!(self.x.xcb().has_error().is_ok());
        while let Some(code) = poll_event_code(self.x.xcb()) {
            self.event(code);
        }
    }

    /// Takes the events libxcb has already read; `true` if there were any.
    fn drain_queued(&mut self) -> bool {
        let mut any = false;
        while let Some(code) = queued_event_code(self.x.xcb()) {
            self.event(code);
            any = true;
        }
        any
    }

    /// Parks the sender when its oldest packet waited too long, and resumes
    /// it when the retry delay has passed; see [`super::park`].
    fn outage_turn(&mut self, now: f64) {
        match self.outage.check(self.flight.oldest_sent_at(), now) {
            Some(Event::Parked { delay_ms, timeouts }) => {
                // What the receiver holds is unknown from here: drop it all,
                // return the leases, and resume with a full refresh.
                self.reset();
                eprintln!(
                    "GPU tail: ACK timeout; parked, full refresh in {delay_ms:.0} ms unless the receiver answers first (timeout {timeouts} of this outage)"
                );
            }
            Some(Event::Retry { retries }) => {
                self.mark_dirty();
                eprintln!("GPU tail: no answer while parked; full refresh (retry {retries})");
            }
            None => {}
        }
        if self.outage.parked() || self.outage.paused() {
            require!(!self.current.image.is_held() && !self.acknowledged.image.is_held());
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
        let video = *locked(&self.shared.control);
        if video.stop {
            return false; // the video worker found the receiver gone
        }
        if self.active_video.w != 0 && (video.failed || now - self.video_hint_at > HINT_LIFETIME_MS)
        {
            self.mark_dirty();
        }
        if self.stats.due(now) {
            eprintln!("{}", self.stats.report(now));
        }
        if self.gate.due(now) {
            eprintln!("{}", self.gate.report(now));
        }
        self.outage_turn(now);
        let idle = self.outage.may_send(self.flight.is_empty()) && self.may_capture() && self.dirty;
        let video_steady = self.active_video.w != 0
            && !video.failed
            && now - self.video_hint_at <= HINT_LIFETIME_MS;
        let spacing = capture_spacing_ms(video_steady, self.video_spacing_ms);
        let spacing_left = spacing - (now - self.captured_at);
        if idle && spacing_left <= 0.0 {
            return self.capture().is_ok();
        }
        // The round trips above (an ACK releases a lease) may have queued a
        // `DamageNotify` that the descriptor poll below would sleep through.
        if self.drain_queued() {
            return true;
        }
        let display = self.x.xcb().as_raw_fd();
        poll(
            &mut [readable(libc::STDIN_FILENO), readable(display)],
            poll_timeout_ms(
                idle.then_some(spacing_left),
                video.authorized || video.leasing,
            ),
        );
        true
    }
}

/// Runs the live consumer on stdin/stdout, one stream socket, until the
/// receiver disconnects; that is the normal end and returns 0 with every
/// lease released. Internal failures and a stuck receiver exit with status 1.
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
    let mut warm = keep_warm();
    if warm.keep_ms() != 0.0 {
        eprintln!("GPU tail keep-warm: {} ms after a capture", warm.keep_ms());
    }
    if live.video_spacing_ms != CAPTURE_SPACING_MS {
        eprintln!(
            "GPU tail: {} ms between tile captures beside a steady video region (lab setting)",
            live.video_spacing_ms
        );
    }
    if live.flight.window() > 1 {
        eprintln!(
            "GPU tail: acknowledgement window {} (lab setting)",
            live.flight.window()
        );
    }
    if live.tail.remembers() {
        eprintln!("GPU tail: history of tiles that left the screen (lab setting)");
    }
    loop {
        // Progress, not pixel changes: static screens and a parked sender are healthy.
        require!(pulse(heartbeat, &mut last_pulse));
        if !live.turn() {
            break;
        }
        // Between turns nothing of this thread is in flight on the queue.
        if warm.due(live.frames.wrapping_add(live.unchanged), now_ms()) {
            pipeline.submit_empty();
        }
    }
    live.reset();
    let video = live.video_join();
    eprintln!("{}", live.stats.report(now_ms()));
    if let Some(line) = live.gate.closing(now_ms(), &video) {
        eprintln!("{line}");
    }
    let Live {
        tail,
        x,
        damage,
        frames,
        unchanged,
        resets,
        outage,
        ..
    } = live;
    tail.close(pipeline);
    damage.destroy(x.xcb());
    drop(x);
    eprintln!(
        "GPU tail stopped: frames={frames} unchanged={unchanged} resets={resets} timeouts={} retries={} videoFrames={} videoBytes={} warmJobs={}",
        outage.total_timeouts, outage.total_retries, video.frames, video.bytes, warm.jobs
    );
    0
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
