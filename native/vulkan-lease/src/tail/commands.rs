// SPDX-License-Identifier: AGPL-3.0-only
//! Recording and submission of one tail packet.

use ash::vk;
use bpane_gpu_clients::clock::now_ms;

use super::history::ATLAS_WORDS;
use super::{Previous, TAIL_OUTPUT_BYTES, Tail, TailPacket, TailParams};
use crate::pipeline::{FrameImage, Pipeline, bytes_of, process_now};
use crate::video::{VideoRect, rect_valid};
use crate::{require, vk_ok};

const COLOR_RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// Acquires an imported image from, or releases it to, its foreign owner.
fn image_boundary(pipeline: &Pipeline, image: &FrameImage, release: bool) {
    if !image.external {
        return;
    }
    let (ours, foreign) = (pipeline.family, vk::QUEUE_FAMILY_FOREIGN_EXT);
    let read = vk::AccessFlags::SHADER_READ;
    let barrier = [vk::ImageMemoryBarrier::default()
        .old_layout(vk::ImageLayout::GENERAL)
        .new_layout(vk::ImageLayout::GENERAL)
        .src_access_mask(if release {
            read
        } else {
            vk::AccessFlags::empty()
        })
        .dst_access_mask(if release {
            vk::AccessFlags::empty()
        } else {
            read
        })
        .src_queue_family_index(if release { ours } else { foreign })
        .dst_queue_family_index(if release { foreign } else { ours })
        .image(image.handle)
        .subresource_range(COLOR_RANGE)];
    let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
    let (from, to) = if release {
        (compute, vk::PipelineStageFlags::BOTTOM_OF_PIPE)
    } else {
        (vk::PipelineStageFlags::TOP_OF_PIPE, compute)
    };
    // SAFETY: the command buffer is recording; the image belongs to this device.
    unsafe {
        pipeline.device.cmd_pipeline_barrier(
            pipeline.command,
            from,
            to,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &barrier,
        );
    }
}

/// Packet flag of a tail with a history (`remembers()` in `tail-common.glsl`).
const HISTORY_FLAG: u32 = 32;

/// Longest the producer of a leased frame is timed separately.
const SOURCE_WAIT_MS: i32 = 250;

/// Blocks until `fd` is readable or `timeout_ms` passed; errors return at once.
fn wait_readable(fd: i32, timeout_ms: i32) {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live, writable pollfd; the descriptor is only polled.
    unsafe { libc::poll(&mut poll, 1, timeout_ms) };
}

impl Tail {
    fn bind(&self, pipeline: &Pipeline, old: &FrameImage, current: &FrameImage) {
        let images = [old, current].map(|image| {
            [vk::DescriptorImageInfo::default()
                .image_view(image.view)
                .image_layout(vk::ImageLayout::GENERAL)]
        });
        let buffers = [&self.state, &self.encoded, &self.output, &self.atlas].map(|buffer| {
            [vk::DescriptorBufferInfo {
                buffer: buffer.handle,
                offset: 0,
                range: buffer.size,
            }]
        });
        let writes: [vk::WriteDescriptorSet<'_>; 6] = std::array::from_fn(|index| {
            let write = vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(index as u32);
            if index < 2 {
                write
                    .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                    .image_info(&images[index])
            } else {
                write
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&buffers[index - 2])
            }
        });
        // SAFETY: set, views and buffers belong to this device and the set is
        // not in use by a pending command buffer.
        unsafe { pipeline.device.update_descriptor_sets(&writes, &[]) };
    }

    /// Records the first `stages` stages, all of them for a packet; `old` is
    /// `None` when it is the current image.
    fn record(
        &self,
        pipeline: &Pipeline,
        old: Option<&FrameImage>,
        current: &FrameImage,
        params: TailParams,
        stages: usize,
    ) {
        self.bind(pipeline, old.unwrap_or(current), current);
        pipeline.begin();
        image_boundary(pipeline, current, false);
        if let Some(old) = old {
            image_boundary(pipeline, old, false);
        }
        // SAFETY: the command buffer is recording; layout and set belong to
        // this device.
        unsafe {
            pipeline.device.cmd_bind_descriptor_sets(
                pipeline.command,
                vk::PipelineBindPoint::COMPUTE,
                self.layout,
                0,
                &[self.set],
                &[],
            );
            pipeline.device.cmd_push_constants(
                pipeline.command,
                self.layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                bytes_of(&params),
            );
        }
        let (x, y) = (params.width.div_ceil(64), params.height.div_ceil(64));
        let compared = params.flags & 1 != 0;
        let listed = self.variant.stages().iter().zip(&self.programs);
        for (stage, program) in listed.take(stages) {
            if stage.difference_only && !compared {
                continue;
            }
            pipeline.storage_barrier();
            let (columns, rows) = stage.groups.count(x, y);
            pipeline.dispatch(*program, columns, rows);
        }
        image_boundary(pipeline, current, true);
        if let Some(old) = old {
            image_boundary(pipeline, old, true);
        }
        pipeline.host_barrier();
        pipeline.end();
    }

    /// Advances the serial and bank and builds the packet's push constants.
    fn begin_packet(&mut self, retained: bool, (w, h): (u32, u32), flags: u32) -> TailParams {
        let valid = self.valid && retained && self.width == w && self.height == h;
        (self.width, self.height) = (w, h);
        self.pending_refresh = !valid;
        self.serial += 1;
        self.pending_bank = 1 - self.bank;
        let none = VideoRect::default();
        self.pending_video = if flags & 16 != 0 { self.video } else { none };
        // A refresh makes the receiver empty its tile cache, so it is where
        // the history's account of that cache starts again.
        let marks = self
            .history
            .as_mut()
            .map(|ledger| ledger.begin(self.serial, !valid, now_ms()));
        let history = if marks.is_some() { HISTORY_FLAG } else { 0 };
        let marks = marks.unwrap_or_default();
        let mut params = TailParams {
            width: w,
            height: h,
            serial: self.serial,
            flags: flags | history | if valid { 1 } else { 2 },
            read_bank: self.bank,
            write_bank: self.pending_bank,
            settled: marks.settled,
            spare1: 0,
            video: self.pending_video,
            previous_video: if valid { self.acked_video } else { none },
            head: marks.head,
            oldest: marks.oldest,
            gesture: marks.gesture,
            cells: if history != 0 { ATLAS_WORDS - 1 } else { 0 },
        };
        // Video pixels are not a lossless cache source. Do not translate them into
        // static content; motion reuse can resume after the repaired exit is ACKed.
        if params.video.w != 0 || params.previous_video.w != 0 {
            params.flags |= 8;
        }
        params
    }

    /// Validates the final header and marks the packet pending.
    fn finish_packet(&mut self, pipeline: &Pipeline, (w, h): (u32, u32)) -> TailPacket {
        let mut out = [0u32; 12];
        out.copy_from_slice(self.output.words(0, 12));
        let sized = out[2] >= 10 && out[2] <= TAIL_OUTPUT_BYTES - 64;
        require!(out[0] == 0x4250_4754 && out[1] == 1 && sized && out[3] == self.serial);
        let counted = out[4..8]
            .iter()
            .fold(0u32, |sum, count| sum.wrapping_add(*count));
        require!(out[9] == w.div_ceil(64) * h.div_ceil(64) && counted == out[9]);
        require!(pipeline.validation_errors() == 0);
        // Tiles the packet copied into the history; none without one.
        let retired = out[11];
        require!(retired <= out[9] && (retired == 0 || self.history.is_some()));
        if let Some(ledger) = &mut self.history {
            ledger.encoded(self.serial, out[7], retired, out[8] != 0);
        }
        self.pending = true;
        // The CPU obtains only a final size/header and an opaque encoded byte span.
        // No raw pixels, hashes, candidate list or encoder scratch are read back.
        TailPacket {
            size: out[2],
            serial: out[3],
            skipped: out[4],
            fills: out[5],
            refs: out[6],
            qoi: out[7],
            scroll: out[8] as i32,
            retired,
            ..TailPacket::default()
        }
    }

    /// Encodes `current` against the acknowledged `previous` image and leaves
    /// the packet pending its ACK.
    pub fn encode(
        &mut self,
        pipeline: &Pipeline,
        previous: Previous<'_>,
        current: &mut FrameImage,
        (w, h): (u32, u32),
        flags: u32,
    ) -> TailPacket {
        let timing = self.run(
            pipeline,
            previous,
            current,
            (w, h),
            flags,
            self.programs.len(),
        );
        TailPacket {
            record_ms: timing.record_ms,
            source_ms: timing.source_ms,
            completion_ms: timing.completion_ms,
            cpu_ms: timing.cpu_ms,
            ..self.finish_packet(pipeline, (w, h))
        }
    }

    /// Diagnostic: runs only the first `stages` stages for this frame pair and
    /// returns how long they took to complete, in milliseconds.
    ///
    /// Nothing becomes pending and the acknowledged state is untouched; the
    /// working state it leaves behind is rewritten by the next packet.
    pub fn time_stages(
        &mut self,
        pipeline: &Pipeline,
        previous: Previous<'_>,
        current: &mut FrameImage,
        size: (u32, u32),
        stages: usize,
    ) -> f64 {
        require!((1..=self.programs.len()).contains(&stages));
        self.run(pipeline, previous, current, size, 0, stages)
            .completion_ms
    }

    /// Records, submits and waits for the first `stages` stages; the returned
    /// packet carries the timings only.
    fn run(
        &mut self,
        pipeline: &Pipeline,
        previous: Previous<'_>,
        current: &mut FrameImage,
        (w, h): (u32, u32),
        flags: u32,
        stages: usize,
    ) -> TailPacket {
        let sized = w >= 32 && h >= 32 && w <= 1920 && h <= 1080;
        require!(!self.pending && sized && self.serial < u32::MAX);
        require!((flags & !28) == 0); // diagnostics plus explicit video-region integration
        require!(rect_valid(self.video, w, h));
        let retained = !matches!(previous, Previous::None);
        let mut old = match previous {
            Previous::Image(image) => Some(image),
            Previous::None | Previous::Same => None,
        };
        let params = self.begin_packet(retained, (w, h), flags);
        let (cpu, start) = (process_now(), now_ms());
        self.record(pipeline, old.as_deref(), current, params, stages);
        let recorded = now_ms();
        // Attribution only: the submission below waits for the same fence, so
        // a timeout or an unusable descriptor here changes nothing.
        let source_ms = match current.ready_fd.filter(|_| !current.ready_consumed) {
            Some(fence) => {
                wait_readable(fence, SOURCE_WAIT_MS);
                now_ms() - recorded
            }
            None => 0.0,
        };
        let waits: Vec<vk::Semaphore> = std::iter::once(&*current)
            .chain(old.as_deref())
            .filter(|frame| frame.ready != vk::Semaphore::null() && !frame.ready_consumed)
            .map(|frame| frame.ready)
            .collect();
        pipeline.submit(&waits);
        vk_ok!(pipeline.wait());
        let (done, cpu) = (now_ms(), process_now() - cpu);
        current.ready_consumed = true;
        if let Some(old) = old.as_mut() {
            old.ready_consumed = true;
        }
        TailPacket {
            record_ms: recorded - start,
            source_ms,
            completion_ms: done - recorded,
            cpu_ms: cpu,
            ..TailPacket::default()
        }
    }
}
