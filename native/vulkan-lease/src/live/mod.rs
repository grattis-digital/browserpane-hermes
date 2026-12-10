// SPDX-License-Identifier: AGPL-3.0-only
//! The live consumer: leases frames from the display driver, encodes them on
//! the GPU and streams the result to one receiver behind an ACK gate, or an
//! ACK window of two to four packets when that lab setting is on.

pub(crate) mod flight;
mod io;
mod listener;
mod main;
mod park;
mod state;
mod stats;
mod video;
mod video_gate;
mod video_worker;
mod warm;
pub mod watch;

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use bpane_gpu_clients::lease::{LeaseConnection, LeaseFrame};
use bpane_gpu_clients::xcb_damage::DamageWatch;

use crate::pipeline::{FrameImage, Pipeline};
use crate::tail::Tail;
use crate::video::VideoRect;

pub use io::{Disconnected, live_begin, live_read, live_u32, live_u64, live_write};
pub use listener::live_listen;
pub use main::live_main;

/// One leased frame and its imported image.
#[derive(Default)]
pub(crate) struct LiveImage {
    image: FrameImage,
    lease: Option<LeaseFrame>,
}

/// What the video worker may currently encode; guarded by the control mutex.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct VideoControl {
    rect: VideoRect,
    width: u32,
    height: u32,
    generation: u32,
    revision: u64,
    hint_at: f64,
    authorized: bool,
    failed: bool,
    /// The worker holds a frame and may be using the shared X connection.
    leasing: bool,
    /// Set by the tile thread to end the worker, and by the worker when the
    /// receiver disconnected during its write, which ends the session.
    stop: bool,
}

/// Counters owned by the video worker and returned when it is joined.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct VideoStats {
    frames: u32,
    discarded: u32,
    bytes: u64,
    capture_ms: f64,
    convert_ms: f64,
    encode_ms: f64,
    write_ms: f64,
    /// Encoder (re)opens, and encodes that failed and ended a region.
    opens: u32,
    failures: u32,
}

/// State shared between the tile thread and the one video worker thread.
///
/// Lock order is `control` then `output`. Tile writes take only `output`.
#[derive(Default)]
pub(crate) struct VideoShared {
    control: Mutex<VideoControl>,
    wake: Condvar,
    output: Mutex<()>,
}

/// Locks a mutex; a poisoned lock still yields its data, as the process
/// aborts on panic and never observes a half-updated state.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The tile processor's state.
pub(crate) struct Live<'p> {
    pipeline: &'p Pipeline,
    tail: Tail,
    x: Arc<LeaseConnection>,
    damage: DamageWatch,
    /// The image the next packet is encoded against: the last acknowledged
    /// one, or with a window above one the last one written.
    acknowledged: LiveImage,
    current: LiveImage,
    /// Packets written and not yet acknowledged.
    flight: flight::Flight,
    epoch: u64,
    dirty: bool,
    /// When the oldest change not yet captured was noticed.
    dirty_at: f64,
    /// Whether, and since when, acknowledgements stopped arriving.
    outage: park::Outage,
    captured_at: f64,
    frames: u32,
    unchanged: u32,
    resets: u32,
    stats: stats::LiveStats,
    shared: Arc<VideoShared>,
    worker: Option<JoinHandle<VideoStats>>,
    desired_video: VideoRect,
    active_video: VideoRect,
    video_width: u32,
    video_height: u32,
    video_hint_at: f64,
    video_enabled: bool,
    /// Spacing between tile captures while a video region is steady.
    video_spacing_ms: f64,
    /// Why the last selection did not use the wanted region.
    video_refusal: Option<video::Refusal>,
    gate: video_gate::VideoGate,
}
