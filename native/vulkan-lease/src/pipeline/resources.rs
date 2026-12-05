// SPDX-License-Identifier: AGPL-3.0-only
//! Buffers, shader programs and descriptor state of a compute context.

use ash::vk;

use super::{Buffer, CAPACITY, OUTPUT_BYTES, Params, Pipeline, Resources};
use crate::{require, require_never, vk_ok};

/// Set layout, pool, set and pipeline layout created together.
pub type DescriptorState = (
    vk::DescriptorSetLayout,
    vk::DescriptorPool,
    vk::DescriptorSet,
    vk::PipelineLayout,
);

impl Pipeline {
    /// The first memory type allowed by `bits` that has all of `flags`.
    pub fn memory_type(&self, bits: u32, flags: vk::MemoryPropertyFlags) -> u32 {
        for index in 0..self.memory.memory_type_count {
            let kind = self.memory.memory_types[index as usize];
            if bits & (1 << index) != 0 && kind.property_flags.contains(flags) {
                return index;
            }
        }
        require_never!("Compatible memory type unavailable")
    }

    /// Creates a buffer with its own allocation. Persistent mapping is
    /// permitted only for the FINAL output allocation: intermediate storage
    /// may be HOST_VISIBLE on UMA, but is never mapped.
    pub fn buffer_create(
        &self,
        bytes: vk::DeviceSize,
        usage: vk::BufferUsageFlags,
        host: bool,
    ) -> Buffer {
        let info = vk::BufferCreateInfo::default()
            .size(bytes)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let flags = if host {
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT
        } else {
            vk::MemoryPropertyFlags::DEVICE_LOCAL
        };
        // SAFETY: the device is live; the buffer and its memory are created
        // together here and released together by `buffer_destroy`.
        unsafe {
            let handle = vk_ok!(self.device.create_buffer(&info, None));
            let required = self.device.get_buffer_memory_requirements(handle);
            let allocate = vk::MemoryAllocateInfo::default()
                .allocation_size(required.size)
                .memory_type_index(self.memory_type(required.memory_type_bits, flags));
            let memory = vk_ok!(self.device.allocate_memory(&allocate, None));
            vk_ok!(self.device.bind_buffer_memory(handle, memory, 0));
            let mapped = if host {
                vk_ok!(
                    self.device
                        .map_memory(memory, 0, bytes, vk::MemoryMapFlags::empty())
                )
            } else {
                std::ptr::null_mut()
            };
            Buffer {
                handle,
                memory,
                size: bytes,
                mapped,
            }
        }
    }

    /// Unmaps, destroys and clears a buffer; a cleared buffer is a no-op.
    pub fn buffer_destroy(&self, buffer: &mut Buffer) {
        // SAFETY: the handles were created by `buffer_create` or the video
        // import on this device (or are null), and are cleared right after.
        unsafe {
            if !buffer.mapped.is_null() {
                self.device.unmap_memory(buffer.memory);
            }
            self.device.destroy_buffer(buffer.handle, None);
            self.device.free_memory(buffer.memory, None);
        }
        *buffer = Buffer::default();
    }

    /// Loads `/usr/share/bpane-vulkan/<name>.spv` as a compute pipeline.
    pub fn shader(&self, name: &str, layout: vk::PipelineLayout) -> vk::Pipeline {
        let code = std::fs::read(format!("/usr/share/bpane-vulkan/{name}.spv"));
        require!(code.is_ok());
        let code = code.unwrap_or_default();
        require!(!code.is_empty() && code.len() <= 131_072 && code.len() % 4 == 0);
        let words: Vec<u32> = code
            .chunks_exact(4)
            .map(|word| u32::from_ne_bytes([word[0], word[1], word[2], word[3]]))
            .collect();
        let module_info = vk::ShaderModuleCreateInfo::default().code(&words);
        // SAFETY: the device is live; the module outlives pipeline creation
        // and is destroyed before returning.
        unsafe {
            let module = vk_ok!(self.device.create_shader_module(&module_info, None));
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(c"main");
            let create = [vk::ComputePipelineCreateInfo::default()
                .stage(stage)
                .layout(layout)];
            let created =
                self.device
                    .create_compute_pipelines(vk::PipelineCache::null(), &create, None);
            let pipelines = vk_ok!(created.map_err(|(_, status)| status));
            self.device.destroy_shader_module(module, None);
            pipelines[0]
        }
    }

    pub(super) fn create_resources(&self) -> Resources {
        let bindings: [vk::DescriptorSetLayoutBinding<'_>; 4] = std::array::from_fn(|index| {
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
        let (descriptors, descriptor_pool, set, layout) =
            self.descriptor_state(&bindings, &[2, 2], size_of::<Params>() as u32);
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        Resources {
            descriptors,
            descriptor_pool,
            set,
            layout,
            intermediate: self.buffer_create(
                u64::from(2 * CAPACITY) * 4,
                storage | vk::BufferUsageFlags::TRANSFER_SRC,
                false,
            ),
            output: self.buffer_create(
                OUTPUT_BYTES,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                true,
            ),
            fixture: self.shader("fixture", layout),
            diff: self.shader("diff", layout),
            compact: self.shader("compact", layout),
            gather: self.shader("gather", layout),
            empty: self.shader("empty", layout),
            bare: self.shader("bare", layout),
        }
    }

    /// Creates a set layout, a one-set pool sized `[images, buffers]`, the
    /// set itself and a pipeline layout with one compute push-constant range.
    pub fn descriptor_state(
        &self,
        bindings: &[vk::DescriptorSetLayoutBinding<'_>],
        counts: &[u32; 2],
        push_bytes: u32,
    ) -> DescriptorState {
        vk_ok!(
            self.try_descriptor_state(bindings, counts, push_bytes)
                .map_err(|(_, status)| status)
        )
    }

    /// As [`Pipeline::descriptor_state`], but a failure destroys what was
    /// created and reports the zero-based step (layout, pool, set, pipeline
    /// layout) with its Vulkan result.
    pub fn try_descriptor_state(
        &self,
        bindings: &[vk::DescriptorSetLayoutBinding<'_>],
        counts: &[u32; 2],
        push_bytes: u32,
    ) -> Result<DescriptorState, (usize, vk::Result)> {
        let layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
        let sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_IMAGE,
                descriptor_count: counts[0],
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_BUFFER,
                descriptor_count: counts[1],
            },
        ];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&sizes);
        let range = [vk::PushConstantRange {
            stage_flags: vk::ShaderStageFlags::COMPUTE,
            offset: 0,
            size: push_bytes,
        }];
        let device = &self.device;
        // SAFETY: the device is live, every create info outlives its call and
        // each failure path destroys exactly the objects created before it.
        unsafe {
            let descriptors = device
                .create_descriptor_set_layout(&layout_info, None)
                .map_err(|status| (0, status))?;
            let layouts = [descriptors];
            let pool = device
                .create_descriptor_pool(&pool_info, None)
                .map_err(|status| {
                    device.destroy_descriptor_set_layout(descriptors, None);
                    (1, status)
                })?;
            let undo = |step: usize, status: vk::Result| {
                device.destroy_descriptor_pool(pool, None);
                device.destroy_descriptor_set_layout(descriptors, None);
                (step, status)
            };
            let allocate = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(pool)
                .set_layouts(&layouts);
            let sets = device
                .allocate_descriptor_sets(&allocate)
                .map_err(|status| undo(2, status))?;
            let pipeline_info = vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&layouts)
                .push_constant_ranges(&range);
            let layout = device
                .create_pipeline_layout(&pipeline_info, None)
                .map_err(|status| undo(3, status))?;
            Ok((descriptors, pool, sets[0], layout))
        }
    }
}
