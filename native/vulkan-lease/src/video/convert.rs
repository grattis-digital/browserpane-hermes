// SPDX-License-Identifier: AGPL-3.0-only
//! One RGBA-to-NV12 compute submission into the raw buffer.

use ash::vk;

use super::{VideoGpu, VideoParams};
use crate::pipeline::{FrameImage, Pipeline, bytes_of};
use crate::{require, vk_ok};

impl VideoGpu {
    /// Acquires or releases the imported image and the imported raw buffer.
    fn boundary(&self, pipeline: &Pipeline, image: &FrameImage, release: bool) {
        let (ours, foreign) = (pipeline.family, vk::QUEUE_FAMILY_FOREIGN_EXT);
        let (source, destination) = if release {
            (ours, foreign)
        } else {
            (foreign, ours)
        };
        let access = |kind: vk::AccessFlags| {
            if release {
                (kind, vk::AccessFlags::empty())
            } else {
                (vk::AccessFlags::empty(), kind)
            }
        };
        let (image_from, image_to) = access(vk::AccessFlags::SHADER_READ);
        let (buffer_from, buffer_to) = access(vk::AccessFlags::SHADER_WRITE);
        let input = [vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::GENERAL)
            .new_layout(vk::ImageLayout::GENERAL)
            .image(image.handle)
            .src_access_mask(image_from)
            .dst_access_mask(image_to)
            .src_queue_family_index(source)
            .dst_queue_family_index(destination)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            })];
        let output = [vk::BufferMemoryBarrier::default()
            .src_access_mask(buffer_from)
            .dst_access_mask(buffer_to)
            .src_queue_family_index(source)
            .dst_queue_family_index(destination)
            .buffer(self.raw.handle)
            .offset(0)
            .size(vk::WHOLE_SIZE)];
        let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
        let (from, to) = if release {
            (compute, vk::PipelineStageFlags::BOTTOM_OF_PIPE)
        } else {
            (vk::PipelineStageFlags::TOP_OF_PIPE, compute)
        };
        // SAFETY: the command buffer is recording; image and buffer belong
        // to this device.
        unsafe {
            pipeline.device.cmd_pipeline_barrier(
                pipeline.command,
                from,
                to,
                vk::DependencyFlags::empty(),
                &[],
                &output[..usize::from(self.external)],
                &input[..usize::from(image.external)],
            );
        }
    }

    /// Converts the `params.rect` crop of `image` to NV12 in the raw buffer
    /// and waits for completion. No CPU access to the raw allocation occurs.
    pub fn convert(
        &self,
        pipeline: &Pipeline,
        image: &mut FrameImage,
        params: VideoParams,
    ) -> bool {
        let source = [vk::DescriptorImageInfo::default()
            .image_view(image.view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let target = [vk::DescriptorBufferInfo {
            buffer: self.raw.handle,
            offset: 0,
            range: self.raw.size,
        }];
        let write = |binding: u32| {
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(binding)
        };
        let writes = [
            write(0)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&source),
            write(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&target),
        ];
        // SAFETY: set, view and buffer belong to this device and the set is
        // not in use by a pending command buffer.
        unsafe { pipeline.device.update_descriptor_sets(&writes, &[]) };
        pipeline.begin();
        self.boundary(pipeline, image, false);
        let compute = vk::PipelineBindPoint::COMPUTE;
        // SAFETY: the command buffer is recording; program, layout and set
        // belong to this device.
        unsafe {
            pipeline
                .device
                .cmd_bind_pipeline(pipeline.command, compute, self.shader);
            pipeline.device.cmd_bind_descriptor_sets(
                pipeline.command,
                compute,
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
            pipeline.device.cmd_dispatch(
                pipeline.command,
                params.stride.div_ceil(32),
                params.rows.div_ceil(16),
                1,
            );
        }
        self.boundary(pipeline, image, true);
        if pipeline.software {
            pipeline.host_barrier();
        }
        pipeline.end();
        let pending = image.ready != vk::Semaphore::null() && !image.ready_consumed;
        let waits = [image.ready];
        pipeline.submit(&waits[..usize::from(pending)]);
        // Completion/ownership only: no CPU access to the raw NV12 allocation.
        vk_ok!(pipeline.wait());
        image.ready_consumed = true;
        require!(pipeline.validation_errors() == 0);
        true
    }
}
