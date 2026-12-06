// SPDX-License-Identifier: AGPL-3.0-only
//! One Vulkan compute context: device, single command buffer and fence, and
//! the diff/compact/gather programs with their two storage buffers.
//!
//! Like the C original this is a fail-closed test and pilot component: every
//! unexpected Vulkan result ends the process through [`crate::vk_ok`] or
//! [`crate::require`]. Objects are destroyed explicitly, in the original
//! order, by [`Pipeline::close`]; nothing here implements `Drop`.

mod commands;
mod context;
pub mod fence;
mod images;
mod resources;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use ash::vk;

use crate::require_never;

pub use commands::{process_now, thread_now};
pub use resources::DescriptorState;

pub const CAPACITY: u32 = 512;
pub const TILE: u32 = 64;
pub const TILE_WORDS: u32 = TILE * TILE;
pub const HEADER_WORDS: u32 = 4 + 4 * CAPACITY;
pub const OUTPUT_BYTES: u64 = (HEADER_WORDS + CAPACITY * TILE_WORDS) as u64 * 4;

/// Plain `u32` push-constant blocks that may be viewed as bytes.
///
/// # Safety
///
/// Implementors are `repr(C)`, consist only of `u32` fields (directly or
/// nested) and therefore contain no padding or invalid bit patterns.
pub unsafe trait PushConstants: Copy {}

/// The bytes of a push-constant block.
pub fn bytes_of<T: PushConstants>(value: &T) -> &[u8] {
    // SAFETY: `PushConstants` guarantees a padding-free plain-data layout, so
    // all `size_of::<T>()` bytes behind the reference are initialized.
    unsafe { std::slice::from_raw_parts(std::ptr::from_ref(value).cast(), size_of::<T>()) }
}

/// Fixture and benchmark parameters shared with the GLSL programs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Params {
    pub width: u32,
    pub height: u32,
    pub scenario: u32,
    pub spare: u32,
}

// SAFETY: `repr(C)` with four `u32` fields.
unsafe impl PushConstants for Params {}

/// A buffer with its dedicated allocation and optional persistent mapping.
pub struct Buffer {
    pub handle: vk::Buffer,
    pub memory: vk::DeviceMemory,
    pub size: vk::DeviceSize,
    mapped: *mut c_void,
}

impl Default for Buffer {
    fn default() -> Self {
        Self {
            handle: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            size: 0,
            mapped: std::ptr::null_mut(),
        }
    }
}

impl Buffer {
    /// `count` host-visible words starting at word `first`.
    ///
    /// Call only after the submission that wrote them has been waited for.
    ///
    /// # Panics
    ///
    /// Panics if the buffer is not mapped or the range exceeds it.
    pub fn words(&self, first: usize, count: usize) -> &[u32] {
        assert!(!self.mapped.is_null() && ((first + count) * 4) as u64 <= self.size);
        // SAFETY: `mapped` is a live, suitably aligned `vkMapMemory` mapping
        // of `size` bytes until `Pipeline::buffer_destroy` clears it, and the
        // range was just checked against `size`.
        unsafe { std::slice::from_raw_parts(self.mapped.cast::<u32>().add(first), count) }
    }

    /// `count` host-visible bytes starting at byte `first`.
    ///
    /// # Panics
    ///
    /// Panics if the buffer is not mapped or the range exceeds it.
    pub fn bytes(&self, first: usize, count: usize) -> &[u8] {
        assert!(!self.mapped.is_null() && (first + count) as u64 <= self.size);
        // SAFETY: as in `words`; bytes have no alignment requirement.
        unsafe { std::slice::from_raw_parts(self.mapped.cast::<u8>().add(first), count) }
    }
}

/// One storage image: fixture-owned, or imported from a leased DMA-BUF with
/// its producer-fence semaphore.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameImage {
    pub handle: vk::Image,
    pub memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    pub ready: vk::Semaphore,
    /// The lease's producer fence, borrowed: valid only while the lease that
    /// came with this image is held. Used to time the producer, never closed.
    pub ready_fd: Option<i32>,
    pub external: bool,
    pub ready_consumed: bool,
}

impl FrameImage {
    /// Whether this slot currently holds an image.
    pub fn is_held(&self) -> bool {
        self.handle != vk::Image::null()
    }
}

/// Wall and CPU time of one submission plus the bytes copied afterwards.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub submit_ms: f64,
    pub wait_ms: f64,
    pub copy_ms: f64,
    pub total_ms: f64,
    pub cpu_ms: f64,
    pub bytes: u32,
}

/// Descriptor state, programs and buffers of the diff/compact/gather pipeline.
pub(crate) struct Resources {
    pub(crate) descriptors: vk::DescriptorSetLayout,
    pub(crate) descriptor_pool: vk::DescriptorPool,
    pub(crate) set: vk::DescriptorSet,
    pub(crate) layout: vk::PipelineLayout,
    pub(crate) fixture: vk::Pipeline,
    pub(crate) diff: vk::Pipeline,
    pub(crate) compact: vk::Pipeline,
    pub(crate) gather: vk::Pipeline,
    pub(crate) empty: vk::Pipeline,
    pub(crate) bare: vk::Pipeline,
    pub(crate) intermediate: Buffer,
    pub(crate) output: Buffer,
}

/// Debug-utils loader and messenger of a validating instance.
struct Messenger {
    loader: ash::ext::debug_utils::Instance,
    handle: vk::DebugUtilsMessengerEXT,
}

/// Loaders of the two descriptor-import device extensions.
///
/// Their entry points are resolved once per device. Only hardware devices
/// enable the extensions; on llvmpipe the loaders exist but are never called.
struct External {
    memory_fd: ash::khr::external_memory_fd::Device,
    semaphore_fd: ash::khr::external_semaphore_fd::Device,
}

impl External {
    fn load(instance: &ash::Instance, device: &ash::Device) -> Self {
        Self {
            memory_fd: ash::khr::external_memory_fd::Device::new(instance, device),
            semaphore_fd: ash::khr::external_semaphore_fd::Device::new(instance, device),
        }
    }
}

/// The compute context. All handles belong to `device` and are used only by
/// the thread that opened it.
pub struct Pipeline {
    pub(crate) instance: ash::Instance,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    external: External,
    memory: vk::PhysicalDeviceMemoryProperties,
    pub queue: vk::Queue,
    pub family: u32,
    pool: vk::CommandPool,
    pub command: vk::CommandBuffer,
    pub fence: vk::Fence,
    pub(crate) resources: Option<Resources>,
    /// CPU copy of the final output buffer (`OUTPUT_BYTES`).
    pub result: Vec<u32>,
    pub software: bool,
    pub live: bool,
    validation_errors: Box<AtomicU32>,
    messenger: Option<Messenger>,
}

impl Pipeline {
    /// Validation-layer errors reported so far.
    pub fn validation_errors(&self) -> u32 {
        self.validation_errors.load(Ordering::SeqCst)
    }

    pub(crate) fn resources(&self) -> &Resources {
        match &self.resources {
            Some(resources) => resources,
            None => require_never!("Pipeline opened without compute resources"),
        }
    }

    /// The mapped final output buffer.
    pub fn output(&self) -> &Buffer {
        &self.resources().output
    }
}
