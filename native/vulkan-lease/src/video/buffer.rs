// SPDX-License-Identifier: AGPL-3.0-only
//! The raw NV12 storage buffer: host-readable only in the software oracle,
//! otherwise the encoder's DMA-BUF imported with
//! `VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT` and never CPU-mapped.

use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd};

use ash::vk;

use super::VideoParams;
use crate::pipeline::{Buffer, Pipeline};

const DMA_BUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
const BACKING_LIMIT: i64 = 4 * 1024 * 1024;
/// The original call expressions, kept so the soft-failure log lines stay
/// byte-identical for anything that matches on them.
const DESCRIPTOR_STEPS: [&str; 4] = [
    "vkCreateDescriptorSetLayout(p->device,&desc,NULL,&v->descriptors)",
    "vkCreateDescriptorPool(p->device,&pool,NULL,&v->pool)",
    "vkAllocateDescriptorSets(p->device,&set,&v->set)",
    "vkCreatePipelineLayout(p->device,&layout,NULL,&v->layout)",
];

/// Reports a soft Vulkan failure and yields `None`.
fn soft<T>(result: Result<T, vk::Result>, call: &str) -> Option<T> {
    result
        .map_err(|status| eprintln!("GPU video: {call} status={}", status.as_raw()))
        .ok()
}

/// NV12 conversion program with its raw output buffer.
pub struct VideoGpu {
    pub(super) raw: Buffer,
    pub(super) descriptors: vk::DescriptorSetLayout,
    pub(super) pool: vk::DescriptorPool,
    pub(super) set: vk::DescriptorSet,
    pub(super) layout: vk::PipelineLayout,
    pub(super) shader: vk::Pipeline,
    pub(super) external: bool,
}

/// Size of the DMA-BUF backing allocation and whether the offset was rewound.
fn backing_bytes(dma: BorrowedFd<'_>) -> (i64, bool) {
    // SAFETY: `dma` is an open descriptor; lseek only moves its offset.
    unsafe {
        let backing = libc::lseek(dma.as_raw_fd(), 0, libc::SEEK_END);
        (
            backing,
            libc::lseek(dma.as_raw_fd(), 0, libc::SEEK_SET) == 0,
        )
    }
}

/// Whether the device can import a DMA-BUF as a storage buffer at all.
fn importable(pipeline: &Pipeline) -> bool {
    let query = vk::PhysicalDeviceExternalBufferInfo::default()
        .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
        .handle_type(DMA_BUF);
    let mut properties = vk::ExternalBufferProperties::default();
    let instance = &pipeline.instance;
    // SAFETY: the physical device belongs to this instance.
    unsafe {
        instance.get_physical_device_external_buffer_properties(
            pipeline.physical,
            &query,
            &mut properties,
        );
    }
    let features = properties
        .external_memory_properties
        .external_memory_features;
    features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
}

/// Binds a duplicate of `dma` to `raw` as its dedicated allocation.
fn import_memory(
    pipeline: &Pipeline,
    raw: &mut Buffer,
    (bytes, kinds): (vk::DeviceSize, u32),
    dma: BorrowedFd<'_>,
) -> Option<()> {
    let duplicate = dma.try_clone_to_owned().ok()?;
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(raw.handle);
    let mut import = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(DMA_BUF)
        .fd(duplicate.as_raw_fd());
    let allocate = vk::MemoryAllocateInfo::default()
        .allocation_size(bytes)
        .memory_type_index(pipeline.memory_type(kinds, vk::MemoryPropertyFlags::empty()))
        .push_next(&mut import)
        .push_next(&mut dedicated);
    // SAFETY: the device is live; a successful import takes ownership of the
    // duplicated descriptor, a failed one leaves it with `duplicate`.
    match unsafe { pipeline.device.allocate_memory(&allocate, None) } {
        Ok(memory) => {
            raw.memory = memory;
            // Ownership moved to the Vulkan allocation; do not close it here.
            let _ = duplicate.into_raw_fd();
        }
        Err(status) => {
            eprintln!("GPU video: import memory status={}", status.as_raw());
            return None;
        }
    }
    // SAFETY: buffer and memory belong to this device and are unbound.
    let bound = unsafe {
        pipeline
            .device
            .bind_buffer_memory(raw.handle, raw.memory, 0)
    };
    soft(
        bound,
        "vkBindBufferMemory(p->device,v->raw.handle,v->raw.memory,0)",
    )
}

/// Imports the encoder's input DMA-BUF as a storage buffer.
fn import_buffer(
    pipeline: &Pipeline,
    raw: &mut Buffer,
    input_bytes: u32,
    dma: BorrowedFd<'_>,
) -> Option<()> {
    if !importable(pipeline) {
        eprintln!("GPU video: storage buffer DMA-BUF import not supported");
        return None;
    }
    let mut external = vk::ExternalMemoryBufferCreateInfo::default().handle_types(DMA_BUF);
    let create = vk::BufferCreateInfo::default()
        .size(u64::from(input_bytes))
        .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .push_next(&mut external);
    // SAFETY: the device is live; the handle is stored in `raw` at once so
    // the caller's cleanup destroys it on every later failure.
    let created = unsafe { pipeline.device.create_buffer(&create, None) };
    raw.handle = soft(
        created,
        "vkCreateBuffer(p->device,&create,NULL,&v->raw.handle)",
    )?;
    raw.size = u64::from(input_bytes);
    // SAFETY: the buffer was just created on this device.
    let required = unsafe { pipeline.device.get_buffer_memory_requirements(raw.handle) };
    // QUERYBUF reports the image size, but DMA-BUF backing allocations are page
    // rounded. Vulkan's alignment requirement must fit the backing FD itself.
    let (backing, rewound) = backing_bytes(dma);
    if backing < 0 || !rewound || (backing as u64) < required.size || backing > BACKING_LIMIT {
        eprintln!(
            "GPU video: storage allocation required={} DMA-BUF bytes={backing}",
            required.size
        );
        return None;
    }
    let loader = ash::khr::external_memory_fd::Device::new(&pipeline.instance, &pipeline.device);
    let mut fd_properties = vk::MemoryFdPropertiesKHR::default();
    // SAFETY: the device enabled VK_KHR_external_memory_fd and `dma` is open.
    let queried =
        unsafe { loader.get_memory_fd_properties(DMA_BUF, dma.as_raw_fd(), &mut fd_properties) };
    soft(
        queried,
        "get(p->device,VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,c->dma_fd,&fdprops)",
    )?;
    let kinds = required.memory_type_bits & fd_properties.memory_type_bits;
    if kinds == 0 {
        eprintln!("GPU video: incompatible DMA-BUF memory types");
        return None;
    }
    import_memory(pipeline, raw, (required.size, kinds), dma)
}

impl VideoGpu {
    /// Creates the conversion program and its `input_bytes` raw buffer.
    ///
    /// Hardware contexts import `dma`; the software oracle allocates a
    /// host-readable buffer instead. `None` means "retain lossless tiles".
    pub fn open(
        pipeline: &Pipeline,
        input_bytes: u32,
        dma: Option<BorrowedFd<'_>>,
    ) -> Option<Self> {
        let mut raw = Buffer::default();
        let external = !pipeline.software;
        let ready = if pipeline.software {
            // Readable raw output exists only in the explicit software oracle.
            let usage = vk::BufferUsageFlags::STORAGE_BUFFER;
            raw = pipeline.buffer_create(u64::from(input_bytes), usage, true);
            Some(())
        } else {
            dma.and_then(|dma| import_buffer(pipeline, &mut raw, input_bytes, dma))
        };
        let state = ready.and_then(|()| {
            let image = vk::DescriptorType::STORAGE_IMAGE;
            let bindings =
                [(0, image), (1, vk::DescriptorType::STORAGE_BUFFER)].map(|(binding, kind)| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(binding)
                        .descriptor_type(kind)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                });
            let push_bytes = size_of::<VideoParams>() as u32;
            let created = pipeline.try_descriptor_state(&bindings, &[1, 1], push_bytes);
            created
                .map_err(|(step, status)| soft::<()>(Err(status), DESCRIPTOR_STEPS[step]))
                .ok()
        });
        let Some((descriptors, pool, set, layout)) = state else {
            eprintln!("GPU video: DMA-BUF/storage setup failed; retaining lossless tiles");
            pipeline.buffer_destroy(&mut raw);
            return None;
        };
        let shader = pipeline.shader("video-nv12", layout);
        Some(Self {
            raw,
            descriptors,
            pool,
            set,
            layout,
            shader,
            external,
        })
    }

    /// Destroys the program, its descriptor state and the raw buffer.
    pub fn close(mut self, pipeline: &Pipeline) {
        // SAFETY: the handles belong to this device and no submission using
        // them is pending; the set is freed with its pool.
        unsafe {
            pipeline.device.destroy_pipeline(self.shader, None);
            pipeline.device.destroy_pipeline_layout(self.layout, None);
            pipeline.device.destroy_descriptor_pool(self.pool, None);
            pipeline
                .device
                .destroy_descriptor_set_layout(self.descriptors, None);
        }
        pipeline.buffer_destroy(&mut self.raw);
    }

    /// The raw NV12 bytes; available only for the software oracle's buffer.
    pub fn raw_bytes(&self) -> &[u8] {
        self.raw.bytes(0, self.raw.size as usize)
    }
}
