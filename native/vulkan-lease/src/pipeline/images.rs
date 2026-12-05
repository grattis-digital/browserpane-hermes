// SPDX-License-Identifier: AGPL-3.0-only
//! Fixture-owned storage images and zero-copy imports of leased DMA-BUFs.

use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd};

use ash::vk;
use bpane_gpu_clients::lease::LeaseFrame;
use bpane_gpu_clients::lease_wire::LeaseReply;

use super::{FrameImage, Params, Pipeline, bytes_of};
use crate::{require, require_never, vk_ok};

const DRM_FORMAT_ARGB8888: u32 = 0x3432_5241;
const DRM_FORMAT_XRGB8888: u32 = 0x3432_5258;
const DRM_FORMAT_ABGR8888: u32 = 0x3432_4241;
const DRM_FORMAT_XBGR8888: u32 = 0x3432_4258;
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

const COLOR_RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

fn image_info<'a>(width: u32, height: u32, format: vk::Format) -> vk::ImageCreateInfo<'a> {
    require!((32..=1920).contains(&width) && (32..=1080).contains(&height));
    vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::STORAGE)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
}

fn lease_format(fourcc: u32) -> vk::Format {
    match fourcc {
        DRM_FORMAT_ARGB8888 | DRM_FORMAT_XRGB8888 => vk::Format::B8G8R8A8_UNORM,
        DRM_FORMAT_ABGR8888 | DRM_FORMAT_XBGR8888 => vk::Format::R8G8B8A8_UNORM,
        _ => require_never!("Unsupported lease fourcc"),
    }
}

/// Size of the DMA-BUF behind `fd`, leaving its offset at zero.
fn descriptor_bytes(fd: BorrowedFd<'_>) -> i64 {
    // SAFETY: `fd` is an open descriptor; lseek only moves its file offset.
    unsafe {
        let size = libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END);
        require!(libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_SET) == 0);
        size
    }
}

/// Loaders of the two descriptor-import device extensions.
struct External {
    memory_fd: ash::khr::external_memory_fd::Device,
    semaphore_fd: ash::khr::external_semaphore_fd::Device,
}

impl Pipeline {
    /// Resolves the import entry points; hardware devices enable both extensions.
    fn external(&self) -> External {
        External {
            memory_fd: ash::khr::external_memory_fd::Device::new(&self.instance, &self.device),
            semaphore_fd: ash::khr::external_semaphore_fd::Device::new(
                &self.instance,
                &self.device,
            ),
        }
    }

    fn view_create(&self, image: vk::Image, format: vk::Format) -> vk::ImageView {
        let view = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(COLOR_RANGE);
        // SAFETY: `image` belongs to this device and has memory bound.
        vk_ok!(unsafe { self.device.create_image_view(&view, None) })
    }

    /// A device-local RGBA8 storage image for the software fixture.
    pub fn image_owned(&self, width: u32, height: u32) -> FrameImage {
        let create = image_info(width, height, vk::Format::R8G8B8A8_UNORM);
        // SAFETY: the device is live; image and memory are created together
        // and released together by `image_destroy`.
        let (handle, memory) = unsafe {
            let handle = vk_ok!(self.device.create_image(&create, None));
            let required = self.device.get_image_memory_requirements(handle);
            let kind = self.memory_type(
                required.memory_type_bits,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            );
            let allocate = vk::MemoryAllocateInfo::default()
                .allocation_size(required.size)
                .memory_type_index(kind);
            let memory = vk_ok!(self.device.allocate_memory(&allocate, None));
            vk_ok!(self.device.bind_image_memory(handle, memory, 0));
            (handle, memory)
        };
        let view = self.view_create(handle, create.format);
        FrameImage {
            handle,
            memory,
            view,
            ..FrameImage::default()
        }
    }

    fn import_properties(&self, wire: &LeaseReply, format: vk::Format) {
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut modifier = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(wire.modifier)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::STORAGE)
            .push_next(&mut modifier)
            .push_next(&mut external);
        let mut properties = vk::ExternalImageFormatProperties::default();
        let mut result = vk::ImageFormatProperties2::default().push_next(&mut properties);
        // SAFETY: the physical device belongs to this instance and the
        // chained query/output structs are live for the call.
        let status = unsafe {
            self.instance.get_physical_device_image_format_properties2(
                self.physical,
                &info,
                &mut result,
            )
        };
        let limits = result.image_format_properties.max_extent;
        if !self.live {
            eprintln!(
                "lease storage import fourcc={:08x} modifier={:016x} stride={} offset={} {}x{} status={}",
                wire.fourcc,
                wire.modifier,
                wire.strides[0],
                wire.offsets[0],
                wire.width,
                wire.height,
                status.err().unwrap_or(vk::Result::SUCCESS).as_raw()
            );
        }
        // Fail closed: never hide a full-image copy or CPU conversion fallback.
        vk_ok!(status);
        let features = properties
            .external_memory_properties
            .external_memory_features;
        require!(features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE));
        require!(wire.width <= limits.width && wire.height <= limits.height);
    }

    fn import_ready(&self, fence: BorrowedFd<'_>) -> vk::Semaphore {
        let info = vk::PhysicalDeviceExternalSemaphoreInfo::default()
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
        let mut properties = vk::ExternalSemaphoreProperties::default();
        // SAFETY: the physical device belongs to this instance.
        unsafe {
            self.instance
                .get_physical_device_external_semaphore_properties(
                    self.physical,
                    &info,
                    &mut properties,
                );
        }
        let importable = vk::ExternalSemaphoreFeatureFlags::IMPORTABLE;
        require!(properties.external_semaphore_features.contains(importable));
        let duplicate = fence.try_clone_to_owned();
        require!(duplicate.is_ok());
        let Ok(duplicate) = duplicate else {
            require_never!("dup")
        };
        // SAFETY: the device is live and has VK_KHR_external_semaphore_fd; a
        // successful import consumes the duplicate, not the lease descriptor.
        unsafe {
            let ready = vk_ok!(
                self.device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
            );
            let import = vk::ImportSemaphoreFdInfoKHR::default()
                .semaphore(ready)
                .flags(vk::SemaphoreImportFlags::TEMPORARY)
                .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
                .fd(duplicate.into_raw_fd());
            vk_ok!(self.external().semaphore_fd.import_semaphore_fd(&import));
            ready
        }
    }

    /// Imports a leased single-plane DMA-BUF as a storage image, with the
    /// producer fence as a temporary semaphore. No pixels are copied.
    pub fn image_import(&self, frame: &LeaseFrame) -> FrameImage {
        let wire = &frame.wire;
        require!(wire.planes == 1 && wire.nfd == 2 && wire.modifier != DRM_FORMAT_MOD_INVALID);
        let format = lease_format(wire.fourcc);
        self.import_properties(wire, format);
        let (Some(plane_fd), Some(fence_fd)) = (frame.descriptor(0), frame.descriptor(1)) else {
            require_never!("Lease descriptors already consumed")
        };
        let planes = [vk::SubresourceLayout::default()
            .offset(u64::from(wire.offsets[0]))
            .row_pitch(u64::from(wire.strides[0]))];
        let mut external = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut modifier = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(wire.modifier)
            .plane_layouts(&planes);
        let create = image_info(wire.width, wire.height, format)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .push_next(&mut modifier)
            .push_next(&mut external);
        // SAFETY: the device is live with the DMA-BUF import extensions;
        // image and imported memory are released together by `image_destroy`.
        let (handle, memory) = unsafe {
            let handle = vk_ok!(self.device.create_image(&create, None));
            let required = self.device.get_image_memory_requirements(handle);
            let fd_size = descriptor_bytes(plane_fd);
            if !self.live {
                eprintln!(
                    "lease memory required={} alignment={} fdBytes={fd_size}",
                    required.size, required.alignment
                );
            }
            require!(fd_size > 0 && fd_size as u64 >= required.size);
            let mut fd_properties = vk::MemoryFdPropertiesKHR::default();
            vk_ok!(self.external().memory_fd.get_memory_fd_properties(
                vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
                plane_fd.as_raw_fd(),
                &mut fd_properties
            ));
            let duplicate = plane_fd.try_clone_to_owned();
            require!(duplicate.is_ok());
            let Ok(duplicate) = duplicate else {
                require_never!("dup")
            };
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(handle);
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
                .fd(duplicate.into_raw_fd());
            let bits = required.memory_type_bits & fd_properties.memory_type_bits;
            let allocate = vk::MemoryAllocateInfo::default()
                .allocation_size(required.size)
                .memory_type_index(self.memory_type(bits, vk::MemoryPropertyFlags::empty()))
                .push_next(&mut import)
                .push_next(&mut dedicated);
            let memory = vk_ok!(self.device.allocate_memory(&allocate, None));
            vk_ok!(self.device.bind_image_memory(handle, memory, 0));
            (handle, memory)
        };
        let view = self.view_create(handle, format);
        let ready = self.import_ready(fence_fd);
        FrameImage {
            handle,
            memory,
            view,
            ready,
            external: true,
            ready_consumed: false,
        }
    }

    /// Destroys and clears an image; its lease (if any) is released separately.
    pub fn image_destroy(&self, image: &mut FrameImage) {
        // SAFETY: the handles were created on this device by `image_owned`
        // or `image_import` and no submission using them is pending.
        unsafe {
            if image.ready != vk::Semaphore::null() {
                self.device.destroy_semaphore(image.ready, None);
            }
            self.device.destroy_image_view(image.view, None);
            self.device.destroy_image(image.handle, None);
            self.device.free_memory(image.memory, None);
        }
        *image = FrameImage::default();
    }

    /// Binds the previous/current images and both storage buffers.
    pub fn images_bind(&self, frames: &[FrameImage; 2]) {
        let resources = self.resources();
        let images = frames.map(|frame| {
            [vk::DescriptorImageInfo::default()
                .image_view(frame.view)
                .image_layout(vk::ImageLayout::GENERAL)]
        });
        let buffers = [&resources.intermediate, &resources.output].map(|buffer| {
            [vk::DescriptorBufferInfo {
                buffer: buffer.handle,
                offset: 0,
                range: buffer.size,
            }]
        });
        let write = |binding: u32| {
            vk::WriteDescriptorSet::default()
                .dst_set(resources.set)
                .dst_binding(binding)
        };
        let writes = [
            write(0)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&images[0]),
            write(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&images[1]),
            write(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&buffers[0]),
            write(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&buffers[1]),
        ];
        // SAFETY: the set, views and buffers belong to this device and the
        // set is not in use by a pending command buffer.
        unsafe { self.device.update_descriptor_sets(&writes, &[]) };
    }

    fn image_barriers(&self, frames: &[FrameImage; 2], release: bool) {
        let barriers = frames.map(|frame| {
            let (acquired, foreign) = (self.family, vk::QUEUE_FAMILY_FOREIGN_EXT);
            let (source, destination) = match (frame.external, release) {
                (false, _) => (vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED),
                (true, true) => (acquired, foreign),
                (true, false) => (foreign, acquired),
            };
            let old = if frame.external {
                vk::ImageLayout::GENERAL
            } else {
                vk::ImageLayout::UNDEFINED
            };
            let shader = vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE;
            vk::ImageMemoryBarrier::default()
                .old_layout(old)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(frame.handle)
                .src_access_mask(if release {
                    vk::AccessFlags::SHADER_READ
                } else {
                    vk::AccessFlags::empty()
                })
                .dst_access_mask(if release {
                    vk::AccessFlags::empty()
                } else {
                    shader
                })
                .src_queue_family_index(source)
                .dst_queue_family_index(destination)
                .subresource_range(COLOR_RANGE)
        });
        let (from, to) = if release {
            (
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            )
        } else {
            (
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COMPUTE_SHADER,
            )
        };
        // SAFETY: the command buffer is recording and the images belong to
        // this device.
        unsafe {
            self.device.cmd_pipeline_barrier(
                self.command,
                from,
                to,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
        }
    }

    fn frame_submit(&self, frames: &[FrameImage; 2], wait: bool) {
        let semaphores = [frames[0].ready, frames[1].ready];
        let stages = [vk::PipelineStageFlags::ALL_COMMANDS; 2];
        let count = if wait { 2 } else { 0 };
        let commands = [self.command];
        let submit = vk::SubmitInfo::default()
            .command_buffers(&commands)
            .wait_semaphores(&semaphores[..count])
            .wait_dst_stage_mask(&stages[..count]);
        // SAFETY: recording is complete; the fence, queue and semaphores
        // belong to this device and the submission is waited for below.
        unsafe {
            vk_ok!(self.device.end_command_buffer(self.command));
            vk_ok!(self.device.reset_fences(&[self.fence]));
            vk_ok!(self.device.queue_submit(self.queue, &[submit], self.fence));
        }
        vk_ok!(self.wait());
        require!(self.validation_errors() == 0);
    }

    /// Resets the command buffer and begins recording.
    pub fn begin(&self) {
        // SAFETY: the previous submission of this command buffer has been
        // waited for, so it may be reset and re-recorded.
        unsafe {
            vk_ok!(
                self.device
                    .reset_command_buffer(self.command, vk::CommandBufferResetFlags::empty())
            );
            vk_ok!(
                self.device
                    .begin_command_buffer(self.command, &vk::CommandBufferBeginInfo::default())
            );
        }
    }

    /// Transitions (or acquires) both images and, for owned images, renders
    /// the synthetic fixture into them.
    pub fn images_prepare(&self, frames: &[FrameImage; 2], params: Params) {
        let resources = self.resources();
        self.begin();
        self.image_barriers(frames, false);
        if !frames[0].external {
            let ready = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ)];
            let compute = vk::PipelineBindPoint::COMPUTE;
            let stage = vk::PipelineStageFlags::COMPUTE_SHADER;
            // SAFETY: the command buffer is recording; pipeline, layout and
            // set belong to this device.
            unsafe {
                self.device
                    .cmd_bind_pipeline(self.command, compute, resources.fixture);
                self.device.cmd_bind_descriptor_sets(
                    self.command,
                    compute,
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
                self.device.cmd_dispatch(
                    self.command,
                    params.width.div_ceil(8),
                    params.height.div_ceil(8),
                    1,
                );
                self.device.cmd_pipeline_barrier(
                    self.command,
                    stage,
                    stage,
                    vk::DependencyFlags::empty(),
                    &ready,
                    &[],
                    &[],
                );
            }
        }
        // Isolated immutable-pair benchmark: producer wait is separate and reported.
        // A live pipeline would put acquire and compute in the same queued submission.
        self.frame_submit(frames, frames[0].external);
    }

    /// Returns imported images to their foreign owner; owned images are a no-op.
    pub fn images_release(&self, frames: &[FrameImage; 2]) {
        if !frames[0].external {
            return;
        }
        self.begin();
        self.image_barriers(frames, true);
        self.frame_submit(frames, false);
    }
}
