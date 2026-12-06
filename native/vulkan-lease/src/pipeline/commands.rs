// SPDX-License-Identifier: AGPL-3.0-only
//! Recording and timed execution of the diff/compact/gather submission.

use ash::vk;
use bpane_gpu_clients::clock::{clock_ms, now_ms};

use super::{CAPACITY, HEADER_WORDS, Params, Pipeline, Sample, TILE_WORDS, bytes_of};
use crate::{require, vk_ok};

/// CPU time of the calling thread in milliseconds.
pub fn thread_now() -> f64 {
    let now = clock_ms(libc::CLOCK_THREAD_CPUTIME_ID);
    require!(now.is_some());
    now.unwrap_or(0.0)
}

/// CPU time of the whole process in milliseconds.
pub fn process_now() -> f64 {
    let now = clock_ms(libc::CLOCK_PROCESS_CPUTIME_ID);
    require!(now.is_some());
    now.unwrap_or(0.0)
}

impl Pipeline {
    /// Records one global memory barrier.
    pub fn memory_barrier(
        &self,
        stages: (vk::PipelineStageFlags, vk::PipelineStageFlags),
        source: vk::AccessFlags,
        destination: vk::AccessFlags,
    ) {
        let barrier = [vk::MemoryBarrier::default()
            .src_access_mask(source)
            .dst_access_mask(destination)];
        // SAFETY: the command buffer is recording.
        unsafe {
            self.device.cmd_pipeline_barrier(
                self.command,
                stages.0,
                stages.1,
                vk::DependencyFlags::empty(),
                &barrier,
                &[],
                &[],
            );
        }
    }

    /// Barrier between two compute stages that read and write storage.
    pub fn storage_barrier(&self) {
        let access = vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE;
        let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
        self.memory_barrier((compute, compute), access, access);
    }

    /// Final barrier making shader writes visible to host reads.
    pub fn host_barrier(&self) {
        self.memory_barrier(
            (
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::HOST,
            ),
            vk::AccessFlags::SHADER_WRITE,
            vk::AccessFlags::HOST_READ,
        );
    }

    /// Binds a compute program and records one dispatch.
    pub fn dispatch(&self, program: vk::Pipeline, x: u32, y: u32) {
        // SAFETY: the command buffer is recording and the program belongs to
        // this device.
        unsafe {
            self.device
                .cmd_bind_pipeline(self.command, vk::PipelineBindPoint::COMPUTE, program);
            self.device.cmd_dispatch(self.command, x, y, 1);
        }
    }

    /// Binds the pipeline's descriptor set and pushes `params`.
    pub(crate) fn bind_params(&self, params: Params) {
        let resources = self.resources();
        // SAFETY: the command buffer is recording; layout and set belong to
        // this device.
        unsafe {
            self.device.cmd_bind_descriptor_sets(
                self.command,
                vk::PipelineBindPoint::COMPUTE,
                resources.layout,
                0,
                &[resources.set],
                &[],
            );
            self.device.cmd_push_constants(
                self.command,
                resources.layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                bytes_of(&params),
            );
        }
    }

    /// Submits an empty command buffer and waits for it. The driver still
    /// queues work to signal the fence, which is all a keep-warm needs.
    pub fn submit_empty(&self) {
        self.begin();
        self.end();
        self.submit(&[]);
        vk_ok!(self.wait());
    }

    /// Ends recording.
    pub fn end(&self) {
        // SAFETY: the command buffer is recording.
        vk_ok!(unsafe { self.device.end_command_buffer(self.command) });
    }

    /// Submits the recorded command buffer with optional wait semaphores.
    pub fn submit(&self, waits: &[vk::Semaphore]) {
        let stages = [vk::PipelineStageFlags::ALL_COMMANDS; 2];
        let commands = [self.command];
        let submit = vk::SubmitInfo::default()
            .command_buffers(&commands)
            .wait_semaphores(waits)
            .wait_dst_stage_mask(&stages[..waits.len()]);
        // SAFETY: recording is complete; fence, queue and semaphores belong
        // to this device. Callers wait for the fence before reusing anything.
        unsafe {
            vk_ok!(self.device.reset_fences(&[self.fence]));
            vk_ok!(self.device.queue_submit(self.queue, &[submit], self.fence));
        }
    }

    /// Records diff, compact and gather (or the single empty program).
    /// Programs are cached; recording is outside timing.
    pub fn record_pipeline(&self, params: Params, empty: bool) {
        let (columns, rows) = (params.width.div_ceil(64), params.height.div_ceil(64));
        require!(columns * rows <= CAPACITY);
        let resources = self.resources();
        self.begin();
        self.bind_params(params);
        self.storage_barrier();
        if empty {
            self.dispatch(resources.empty, 1, 1);
        } else {
            self.dispatch(resources.diff, columns, rows);
            self.storage_barrier();
            self.dispatch(resources.compact, 1, 1);
            self.storage_barrier();
            self.dispatch(resources.gather, columns * rows, 1);
        }
        self.host_barrier();
        self.end();
    }

    /// Submits the recorded pipeline, waits, and copies the used output.
    pub fn pipeline_run(&mut self) -> Sample {
        let (start, cpu) = (now_ms(), thread_now());
        self.submit(&[]);
        let submitted = now_ms();
        vk_ok!(self.wait());
        let completed = now_ms();
        // The first CPU data access is AFTER the entire diff/scan/gather submission.
        let header: [u32; 4] = std::array::from_fn(|index| self.output().words(0, 4)[index]);
        let [commands, raw, tiles, version] = header;
        require!(
            tiles > 0 && tiles <= CAPACITY && commands <= tiles && raw <= commands && version == 1
        );
        let command_words = commands as usize * 4;
        let raw_words = raw as usize * TILE_WORDS as usize;
        let resources = match &self.resources {
            Some(resources) => resources,
            None => return Sample::default(),
        };
        self.result[..4].copy_from_slice(&header);
        self.result[4..4 + command_words].copy_from_slice(resources.output.words(4, command_words));
        let payload = HEADER_WORDS as usize;
        self.result[payload..payload + raw_words]
            .copy_from_slice(resources.output.words(payload, raw_words));
        let (copied, used) = (now_ms(), thread_now() - cpu);
        require!(self.validation_errors() == 0);
        Sample {
            submit_ms: submitted - start,
            wait_ms: completed - submitted,
            copy_ms: copied - completed,
            total_ms: copied - start,
            cpu_ms: used,
            bytes: 16 + commands * 16 + raw * TILE_WORDS * 4,
        }
    }
}
