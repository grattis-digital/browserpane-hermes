// SPDX-License-Identifier: AGPL-3.0-only
//! The GPU tail: a compute encoder of a few dispatched stages whose only
//! CPU-visible result is a final header and an opaque encoded byte span.

mod client;
mod commands;
mod history;
mod main;
mod qoi;
mod recall;
mod selftest;
mod stages;
mod transport;
mod variant;
mod window;

use ash::vk;

use self::history::Ledger;
use crate::pipeline::{Buffer, CAPACITY, FrameImage, Pipeline, PushConstants};
use crate::require;
use crate::video::VideoRect;

pub use client::TailClient;
pub use main::tail_main;
pub use qoi::qoi_decode;
pub use recall::tail_history_main;
pub use selftest::{client_negative, decoder_tests};
pub use stages::tail_stages_main;
pub use transport::tail_transport;
pub use variant::Variant;
pub use window::tail_window_main;

/// The `State` block of `tail-common.glsl`, in bytes: its 13957 words and
/// the four of each history entry, rounded up to sixteen bytes.
pub const TAIL_STATE_BYTES: u64 = (13957 + 4 * history::SLOTS as u64).next_multiple_of(4) * 4;
/// The atlas of a tail without a history: bound, never addressed.
const ATLAS_UNUSED_BYTES: u64 = 4096;
/// Words of one tile in the encoded buffer: the larger of the two layouts
/// (`SLOT_WORDS` and `STAGE_WORDS` in `tail-common.glsl`).
pub const TAIL_SLOT_WORDS: u32 = 4352;
pub const TAIL_OUTPUT_BYTES: u32 = 9 * 1024 * 1024;
/// Encoded bytes start after the sixteen header words.
const PACKET_OFFSET: usize = 64;

/// Push constants of the tail programs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TailParams {
    width: u32,
    height: u32,
    serial: u32,
    flags: u32,
    read_bank: u32,
    write_bank: u32,
    /// The history's mark of the tokens old enough to keep; zero without one.
    settled: u32,
    spare1: u32,
    video: VideoRect,
    previous_video: VideoRect,
    /// The history's marks for this packet and the atlas size in words less
    /// one; all zero without a history.
    head: u32,
    oldest: u32,
    gesture: u32,
    cells: u32,
}

// SAFETY: `repr(C)`, twelve `u32` fields and two `VideoRect`s of four `u32` each.
unsafe impl PushConstants for TailParams {}

const _: () = assert!(size_of::<TailParams>() == 80);

/// Sender state: programs, device buffers and the ACK-gated cache bank.
pub struct Tail {
    descriptors: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    layout: vk::PipelineLayout,
    variant: Variant,
    /// One program per stage of `variant`.
    programs: Vec<vk::Pipeline>,
    state: Buffer,
    encoded: Buffer,
    output: Buffer,
    /// Pixels of the tiles the history holds; one unused page without one.
    atlas: Buffer,
    /// The history's bookkeeping, if this tail keeps one.
    history: Option<Ledger>,
    serial: u32,
    acked: u32,
    bank: u32,
    width: u32,
    height: u32,
    pending_bank: u32,
    pending: bool,
    /// The pending packet is a full refresh, not a difference.
    pending_refresh: bool,
    valid: bool,
    /// Video region excluded from lossless tiles when flag 16 is set.
    pub video: VideoRect,
    acked_video: VideoRect,
    pending_video: VideoRect,
}

/// The acknowledged image a packet is encoded against.
pub enum Previous<'a> {
    /// Nothing retained: a first frame or a full refresh.
    None,
    /// The current image is also the acknowledged one.
    Same,
    /// A distinct retained image.
    Image(&'a mut FrameImage),
}

/// Header of one encoded packet; the bytes stay in the mapped output buffer.
#[derive(Clone, Copy, Debug, Default)]
pub struct TailPacket {
    pub size: u32,
    pub serial: u32,
    pub skipped: u32,
    pub fills: u32,
    pub refs: u32,
    pub qoi: u32,
    pub scroll: i32,
    /// Acknowledged tiles this packet copied into the history.
    pub retired: u32,
    pub record_ms: f64,
    /// Part of `completion_ms` spent before the leased frame's producer was
    /// done; zero for a frame without a fence or with one already consumed.
    pub source_ms: f64,
    pub completion_ms: f64,
    pub cpu_ms: f64,
}

impl Tail {
    /// Creates the programs of `variant` and the buffers on `pipeline`'s
    /// device. With `history` the tail keeps the tiles that leave the screen
    /// and references them when they return; without it a packet is what it
    /// always was.
    pub fn open(pipeline: &Pipeline, variant: Variant, history: bool) -> Self {
        let bindings: [vk::DescriptorSetLayoutBinding<'_>; 6] = std::array::from_fn(|index| {
            let kind = if index < 2 {
                vk::DescriptorType::STORAGE_IMAGE
            } else {
                vk::DescriptorType::STORAGE_BUFFER
            };
            vk::DescriptorSetLayoutBinding::default()
                .binding(index as u32)
                .descriptor_type(kind)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        });
        let (descriptors, pool, set, layout) =
            pipeline.descriptor_state(&bindings, &[2, 4], size_of::<TailParams>() as u32);
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let state = pipeline.buffer_create(TAIL_STATE_BYTES, storage, false);
        let encoded =
            pipeline.buffer_create(u64::from(CAPACITY * TAIL_SLOT_WORDS * 4), storage, false);
        let output = pipeline.buffer_create(u64::from(TAIL_OUTPUT_BYTES), storage, true);
        let atlas_bytes = if history {
            u64::from(history::ATLAS_WORDS) * 4
        } else {
            ATLAS_UNUSED_BYTES
        };
        let atlas = pipeline.buffer_create(atlas_bytes, storage, false);
        Self {
            descriptors,
            pool,
            set,
            layout,
            variant,
            programs: variant
                .stage_names()
                .map(|name| pipeline.shader(name, layout))
                .collect(),
            state,
            encoded,
            output,
            atlas,
            history: history.then(Ledger::new),
            serial: 0,
            acked: 0,
            bank: 0,
            width: 0,
            height: 0,
            pending_bank: 0,
            pending: false,
            pending_refresh: false,
            valid: false,
            video: VideoRect::default(),
            acked_video: VideoRect::default(),
            pending_video: VideoRect::default(),
        }
    }

    /// Destroys the tail's objects; no packet may be pending.
    pub fn close(mut self, pipeline: &Pipeline) {
        require!(!self.pending);
        // SAFETY: the programs belong to this device and nothing is pending.
        unsafe {
            for program in self.programs.drain(..) {
                pipeline.device.destroy_pipeline(program, None);
            }
        }
        pipeline.buffer_destroy(&mut self.state);
        pipeline.buffer_destroy(&mut self.encoded);
        pipeline.buffer_destroy(&mut self.output);
        pipeline.buffer_destroy(&mut self.atlas);
        // SAFETY: as above; the set is freed with its pool.
        unsafe {
            pipeline.device.destroy_pipeline_layout(self.layout, None);
            pipeline.device.destroy_descriptor_pool(self.pool, None);
            pipeline
                .device
                .destroy_descriptor_set_layout(self.descriptors, None);
        }
    }

    /// Commits the pending packet if `serial` acknowledges exactly it.
    pub fn ack(&mut self, serial: u32) -> bool {
        if !self.pending || serial != self.serial {
            return false;
        }
        self.bank = self.pending_bank;
        self.acked = serial;
        self.valid = true;
        self.pending = false;
        self.acked_video = self.pending_video;
        if let Some(ledger) = &mut self.history {
            ledger.acknowledged(serial);
        }
        true
    }

    /// Drops the pending packet; `reset` also invalidates the acknowledged state.
    pub fn reject(&mut self, reset: bool) {
        require!(self.pending);
        self.pending = false;
        if reset {
            self.valid = false;
        }
        // The history keeps what the packet retired: those tiles were
        // acknowledged before it. After a reset the refresh empties it.
        if let Some(ledger) = &mut self.history {
            ledger.dropped();
        }
    }

    /// Forces the next packet to be a full refresh.
    pub fn reset(&mut self) {
        require!(!self.pending);
        self.valid = false;
    }

    /// The stage list this tail runs.
    pub fn variant(&self) -> Variant {
        self.variant
    }

    /// Whether this tail keeps a history of the tiles that left the screen.
    pub fn remembers(&self) -> bool {
        self.history.is_some()
    }

    /// Lets tokens expire after `reach` encoded tiles instead of the limit
    /// the viewer's cache allows, and keeps the tiles whose tokens are
    /// `settle_ms` old instead of the live worker's age, so that an evidence
    /// run can reach the first and does not depend on a clock for the second.
    /// Only before the first packet, and only on a tail with a history.
    pub(crate) fn tune_history(&mut self, reach: u32, settle_ms: f64) {
        require!(self.history.is_some() && self.serial == 0);
        self.history = Some(Ledger::tuned(reach, settle_ms));
    }

    /// Serial of the newest encoded packet.
    pub fn serial(&self) -> u32 {
        self.serial
    }

    /// Frame size of the newest encoded packet.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Video region the receiver has acknowledged.
    pub fn acked_video(&self) -> VideoRect {
        self.acked_video
    }

    /// Whether a packet awaits its ACK.
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// Whether the pending `packet` would change nothing at the receiver: it
    /// is a difference with no fill, cache reference, encoded tile or scroll,
    /// and it keeps the acknowledged video region. Such a packet can be
    /// dropped with `reject(false)`; the acknowledged state already matches.
    pub fn unchanged(&self, packet: &TailPacket) -> bool {
        self.pending
            && !self.pending_refresh
            && self.pending_video == self.acked_video
            && (packet.fills, packet.refs, packet.qoi, packet.scroll) == (0, 0, 0, 0)
    }

    /// Serial of the last acknowledged packet.
    pub fn acked(&self) -> u32 {
        self.acked
    }

    /// The encoded bytes of `packet`, in the final mapped GPU buffer.
    ///
    /// Valid until the next [`Tail::encode`]; the borrow enforces that.
    pub fn packet_bytes(&self, packet: &TailPacket) -> &[u8] {
        self.output.bytes(PACKET_OFFSET, packet.size as usize)
    }
}
