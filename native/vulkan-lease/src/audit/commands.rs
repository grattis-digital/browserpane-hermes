// SPDX-License-Identifier: AGPL-3.0-only
//! Command recording and post-sample correctness checks for the audit.

use ash::vk;

use super::{REPEAT, Stage};
use crate::oracle::{Oracle, result_check};
use crate::pipeline::{CAPACITY, HEADER_WORDS, Params, Pipeline, TILE_WORDS};
use crate::{require, vk_ok};

const SHADER: vk::AccessFlags = vk::AccessFlags::from_raw(
    vk::AccessFlags::SHADER_READ.as_raw() | vk::AccessFlags::SHADER_WRITE.as_raw(),
);
const TRANSFER: vk::AccessFlags = vk::AccessFlags::from_raw(
    vk::AccessFlags::TRANSFER_READ.as_raw() | vk::AccessFlags::TRANSFER_WRITE.as_raw(),
);

impl Pipeline {
    fn compute_barrier(&self) {
        let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
        self.memory_barrier(
            (compute | vk::PipelineStageFlags::TRANSFER, compute),
            SHADER | TRANSFER,
            SHADER,
        );
    }

    /// Records `repeats` executions of the pipeline prefix up to `stage`.
    pub(super) fn audit_record(&self, params: Params, stage: Stage, repeats: u32) {
        require!(repeats == 1 || repeats == REPEAT);
        let resources = self.resources();
        let (x, y) = (params.width.div_ceil(64), params.height.div_ceil(64));
        self.begin();
        self.bind_params(params);
        for _ in 0..repeats {
            // Reused output/scratch have explicit RAW/WAR/WAW dependencies, including
            // between repetitions. Batching must not obtain speed from data races.
            self.compute_barrier();
            if stage == Stage::Empty {
                self.dispatch(resources.empty, 1, 1);
                continue;
            }
            let first = if stage == Stage::Bare {
                resources.bare
            } else {
                resources.diff
            };
            self.dispatch(first, x, y);
            if stage >= Stage::Compact {
                self.compute_barrier();
                self.dispatch(resources.compact, 1, 1);
            }
            if stage == Stage::Full {
                self.compute_barrier();
                self.dispatch(resources.gather, x * y, 1);
            }
        }
        // Same final host visibility contract in all modes. No copy occurs here.
        self.host_barrier();
        self.end();
    }

    fn scratch_read_for_oracle(&self) {
        // Diagnostic correctness read AFTER the complete timed sample. This is not
        // an intermediate readback in the measured or production processing path.
        let resources = self.resources();
        let (compute, transfer) = (
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::PipelineStageFlags::TRANSFER,
        );
        self.begin();
        self.memory_barrier((compute, transfer), vk::AccessFlags::SHADER_WRITE, TRANSFER);
        let copy = [vk::BufferCopy {
            src_offset: 0,
            dst_offset: 0,
            size: u64::from(2 * CAPACITY) * 4,
        }];
        // SAFETY: the command buffer is recording; both buffers belong to
        // this device and are at least `copy.size` bytes.
        unsafe {
            self.device.cmd_copy_buffer(
                self.command,
                resources.intermediate.handle,
                resources.output.handle,
                &copy,
            );
        }
        self.memory_barrier(
            (transfer, vk::PipelineStageFlags::HOST),
            vk::AccessFlags::TRANSFER_WRITE,
            vk::AccessFlags::HOST_READ,
        );
        self.end();
        self.submit(&[]);
        vk_ok!(self.wait());
    }

    fn compact_check(&self, tiles: u32, oracle: &Oracle) {
        let out = self.output().words(0, HEADER_WORDS as usize);
        let (mut commands, mut raw) = (0u32, 0u32);
        for tile in 0..tiles {
            let flags = oracle.flags[tile as usize];
            if flags & 1 == 0 {
                continue;
            }
            require!(commands < out[0]);
            let c = &out[(4 + 4 * commands) as usize..][..4];
            commands += 1;
            let is_raw = flags & 2 != 0;
            require!(
                c[0] == tile
                    && c[1] == if is_raw { 2 } else { 1 }
                    && c[2] == oracle.colors[tile as usize]
                    && c[3] == if is_raw { raw } else { 0 }
            );
            raw += u32::from(is_raw);
        }
        require!(commands == out[0] && raw == out[1]);
    }

    /// Checks the device output of one audited stage against the oracle.
    pub(super) fn audit_check(&mut self, params: Params, oracle: &Oracle, stage: Stage) {
        let tiles = params.width.div_ceil(64) * params.height.div_ceil(64);
        if stage == Stage::Bare || stage == Stage::Classify {
            self.scratch_read_for_oracle();
            let out = self.output().words(0, 2 * CAPACITY as usize);
            for tile in 0..tiles as usize {
                let flags = oracle.flags[tile];
                require!(
                    out[tile]
                        == if stage == Stage::Bare {
                            flags & 1
                        } else {
                            flags
                        }
                );
                if stage == Stage::Classify {
                    require!(out[CAPACITY as usize + tile] == oracle.colors[tile]);
                }
            }
        } else {
            let header: [u32; 4] = std::array::from_fn(|index| self.output().words(0, 4)[index]);
            require!(
                header[2] == tiles
                    && header[3] == 1
                    && header[0] <= tiles
                    && header[1] <= header[0]
            );
            if stage == Stage::Compact {
                self.compact_check(tiles, oracle);
            } else {
                let head = 4 + 4 * header[0] as usize;
                let payload = header[1] as usize * TILE_WORDS as usize;
                let first = HEADER_WORDS as usize;
                if let Some(resources) = &self.resources {
                    self.result[..head].copy_from_slice(resources.output.words(0, head));
                    self.result[first..first + payload]
                        .copy_from_slice(resources.output.words(first, payload));
                }
                result_check(self, params, oracle, stage == Stage::Empty);
            }
        }
        require!(self.validation_errors() == 0);
    }
}
