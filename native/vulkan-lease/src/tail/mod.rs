// SPDX-License-Identifier: AGPL-3.0-only
//! The GPU tail: a compute encoder of a few dispatched stages whose only
//! CPU-visible result is a final header and an opaque encoded byte span.

mod client;
mod commands;
mod main;
mod qoi;
mod selftest;
mod stages;
mod transport;
mod variant;
mod window;

use ash::vk;

use crate::pipeline::{Buffer, CAPACITY, FrameImage, Pipeline, PushConstants};
use crate::require;
use crate::video::VideoRect;

pub use client::TailClient;
pub use main::tail_main;
pub use qoi::qoi_decode;
pub use selftest::{client_negative, decoder_tests};
pub use stages::tail_stages_main;
pub use transport::tail_transport;
pub use variant::Variant;
pub use window::tail_window_main;

/// The `State` block of `tail-common.glsl`, in bytes.
pub const TAIL_STATE_BYTES: u64 = 8325 * 4;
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
    spare0: u32,
    spare1: u32,
    video: VideoRect,
    previous_video: VideoRect,
}

// SAFETY: `repr(C)`, eight `u32` fields and two `VideoRect`s of four `u32` each.
unsafe impl PushConstants for TailParams {}

const _: () = assert!(size_of::<TailParams>() == 64);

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
    pub record_ms: f64,
    /// Part of `completion_ms` spent before the leased frame's producer was
    /// done; zero for a frame without a fence or with one already consumed.
    pub source_ms: f64,
    pub completion_ms: f64,
    pub cpu_ms: f64,
}

impl Tail {
    /// Creates the programs of `variant` and the buffers on `pipeline`'s
    /// device.
    pub fn open(pipeline: &Pipeline, variant: Variant) -> Self {
        let bindings: [vk::DescriptorSetLayoutBinding<'_>; 5] = std::array::from_fn(|index| {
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
            pipeline.descriptor_state(&bindings, &[2, 3], size_of::<TailParams>() as u32);
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let state = pipeline.buffer_create(TAIL_STATE_BYTES, storage, false);
        let encoded =
            pipeline.buffer_create(u64::from(CAPACITY * TAIL_SLOT_WORDS * 4), storage, false);
        let output = pipeline.buffer_create(u64::from(TAIL_OUTPUT_BYTES), storage, true);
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
        true
    }

    /// Drops the pending packet; `reset` also invalidates the acknowledged state.
    pub fn reject(&mut self, reset: bool) {
        require!(self.pending);
        self.pending = false;
        if reset {
            self.valid = false;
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
