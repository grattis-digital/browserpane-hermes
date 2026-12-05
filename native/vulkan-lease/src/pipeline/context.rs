// SPDX-License-Identifier: AGPL-3.0-only
//! Instance, exact device selection, shader programs and teardown.

use std::ffi::{CStr, c_void};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::sync::atomic::{AtomicU32, Ordering};

use ash::vk;

use super::{External, Messenger, OUTPUT_BYTES, Pipeline};
use crate::{require, vk_ok};

unsafe extern "system" fn debug_message(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _kind: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    user: *mut c_void,
) -> vk::Bool32 {
    // SAFETY: `user` is the pipeline's boxed counter, which outlives the
    // messenger; the loader passes valid callback data with a C string.
    unsafe {
        if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            (*user.cast::<AtomicU32>()).fetch_add(1, Ordering::SeqCst);
        }
        eprintln!(
            "validation: {}",
            CStr::from_ptr((*data).p_message).to_string_lossy()
        );
    }
    vk::FALSE
}

fn create_instance(validation: bool) -> ash::Instance {
    let entry = ash::Entry::linked();
    let app = vk::ApplicationInfo::default()
        .application_name(c"bpane-vulkan-pilot")
        .api_version(vk::API_VERSION_1_2);
    let layers = [c"VK_LAYER_KHRONOS_validation".as_ptr()];
    let extensions = [ash::ext::debug_utils::NAME.as_ptr()];
    let count = usize::from(validation);
    let create = vk::InstanceCreateInfo::default()
        .application_info(&app)
        .enabled_layer_names(&layers[..count])
        .enabled_extension_names(&extensions[..count]);
    // The instance keeps its own dispatch table; the entry is not needed again.
    // SAFETY: the create info and the strings it points to outlive the call.
    vk_ok!(unsafe { entry.create_instance(&create, None) })
}

fn create_messenger(instance: &ash::Instance, errors: &AtomicU32) -> Messenger {
    let severity = vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
        | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING;
    let kinds = vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
        | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
        | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE;
    let debug = vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(severity)
        .message_type(kinds)
        .pfn_user_callback(Some(debug_message))
        .user_data(std::ptr::from_ref(errors).cast_mut().cast());
    let loader = ash::ext::debug_utils::Instance::new(&ash::Entry::linked(), instance);
    // SAFETY: the instance enabled VK_EXT_debug_utils; `errors` is boxed by
    // the pipeline and freed only after the messenger is destroyed.
    let handle = vk_ok!(unsafe { loader.create_debug_utils_messenger(&debug, None) });
    Messenger { loader, handle }
}

/// `st_rdev` of the render node the hardware device must be backed by.
fn render_node() -> (u32, u32) {
    let node = std::fs::metadata("/dev/bpane-render");
    require!(
        node.as_ref()
            .is_ok_and(|node| node.file_type().is_char_device())
    );
    let device = node.map_or(0, |node| node.rdev());
    (libc::major(device), libc::minor(device))
}

fn select_physical(instance: &ash::Instance, software: bool) -> vk::PhysicalDevice {
    // SAFETY: the instance is live.
    let devices = vk_ok!(unsafe { instance.enumerate_physical_devices() });
    require!(!devices.is_empty() && devices.len() <= 16);
    let node = if software { (0, 0) } else { render_node() };
    let mut selected = vk::PhysicalDevice::null();
    for device in devices {
        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
        if !software {
            properties = properties.push_next(&mut drm);
        }
        // SAFETY: `device` came from this instance; the chained output
        // structs are live for the call.
        unsafe { instance.get_physical_device_properties2(device, &mut properties) };
        let properties = properties.properties;
        let matches = if software {
            driver.driver_id == vk::DriverId::MESA_LLVMPIPE
        } else {
            driver.driver_id == vk::DriverId::MESA_V3DV
                && drm.has_render != 0
                && (drm.render_major, drm.render_minor) == (i64::from(node.0), i64::from(node.1))
        };
        if !matches {
            continue;
        }
        require!(selected == vk::PhysicalDevice::null());
        selected = device;
        let name = properties
            .device_name_as_c_str()
            .unwrap_or(c"")
            .to_string_lossy();
        eprintln!(
            "Vulkan device={name} driver={} api={}",
            driver.driver_id.as_raw(),
            properties.api_version
        );
        require!(properties.api_version >= vk::API_VERSION_1_2);
        require!(properties.limits.max_compute_work_group_invocations >= 256);
        require!(properties.limits.max_compute_shared_memory_size >= 4096);
        require!(u64::from(properties.limits.max_storage_buffer_range) >= OUTPUT_BYTES);
    }
    require!(selected != vk::PhysicalDevice::null());
    selected
}

fn compute_family(instance: &ash::Instance, physical: vk::PhysicalDevice) -> u32 {
    // SAFETY: `physical` came from this instance.
    let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
    require!(!families.is_empty() && families.len() <= 16);
    let family = families.iter().position(|family| {
        family.queue_count != 0 && family.queue_flags.contains(vk::QueueFlags::COMPUTE)
    });
    require!(family.is_some());
    family.unwrap_or(0) as u32
}

fn create_device(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    family: u32,
    software: bool,
) -> ash::Device {
    // SAFETY: `physical` came from this instance.
    let supported = unsafe { instance.get_physical_device_features(physical) };
    require!(supported.shader_storage_image_read_without_format != 0);
    let enabled =
        vk::PhysicalDeviceFeatures::default().shader_storage_image_read_without_format(true);
    let priorities = [0.25f32];
    let queues = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(&priorities)];
    let extensions = [
        ash::khr::external_memory_fd::NAME.as_ptr(),
        ash::ext::external_memory_dma_buf::NAME.as_ptr(),
        ash::ext::image_drm_format_modifier::NAME.as_ptr(),
        ash::khr::external_semaphore_fd::NAME.as_ptr(),
        ash::ext::queue_family_foreign::NAME.as_ptr(),
    ];
    let count = if software { 0 } else { extensions.len() };
    let create = vk::DeviceCreateInfo::default()
        .queue_create_infos(&queues)
        .enabled_features(&enabled)
        .enabled_extension_names(&extensions[..count]);
    // SAFETY: the create info and everything it points to outlive the call.
    vk_ok!(unsafe { instance.create_device(physical, &create, None) })
}

impl Pipeline {
    /// Opens the full diff/compact/gather pipeline on llvmpipe (`software`)
    /// or on the V3DV device backed by `/dev/bpane-render`.
    pub fn open(software: bool, validation: bool) -> Self {
        Self::open_context(software, validation, false)
    }

    /// Opens a hardware context without the tile programs, for the video worker.
    pub fn open_video() -> Self {
        let mut pipeline = Self::open_context(false, false, true);
        pipeline.live = true;
        pipeline
    }

    fn open_context(software: bool, validation: bool, video: bool) -> Self {
        let validation_errors = Box::new(AtomicU32::new(0));
        let instance = create_instance(validation);
        let messenger = validation.then(|| create_messenger(&instance, &validation_errors));
        let physical = select_physical(&instance, software);
        // SAFETY: `physical` came from this instance.
        let memory = unsafe { instance.get_physical_device_memory_properties(physical) };
        let family = compute_family(&instance, physical);
        let device = create_device(&instance, physical, family, software);
        let external = External::load(&instance, &device);
        let pool_info = vk::CommandPoolCreateInfo::default()
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
            .queue_family_index(family);
        // SAFETY: the device is live; each create info outlives its call and
        // every returned handle is destroyed in `close`.
        let (queue, pool, command, fence) = unsafe {
            let queue = device.get_device_queue(family, 0);
            let pool = vk_ok!(device.create_command_pool(&pool_info, None));
            let allocate = vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            let commands = vk_ok!(device.allocate_command_buffers(&allocate));
            let fence = vk_ok!(device.create_fence(&vk::FenceCreateInfo::default(), None));
            (queue, pool, commands[0], fence)
        };
        let mut pipeline = Self {
            instance,
            physical,
            device,
            external,
            memory,
            queue,
            family,
            pool,
            command,
            fence,
            resources: None,
            result: Vec::new(),
            software,
            live: false,
            validation_errors,
            messenger,
        };
        if !video {
            pipeline.resources = Some(pipeline.create_resources());
            pipeline.result = vec![0; (OUTPUT_BYTES / 4) as usize];
        }
        pipeline
    }

    /// Destroys everything in the original order and requires that the
    /// validation layer reported no error.
    pub fn close(mut self) {
        if let Some(mut resources) = self.resources.take() {
            let programs = [
                resources.fixture,
                resources.diff,
                resources.compact,
                resources.gather,
                resources.empty,
                resources.bare,
            ];
            // SAFETY: all handles belong to this device and no submission is
            // pending (every submit in this crate is waited for).
            unsafe {
                for program in programs {
                    self.device.destroy_pipeline(program, None);
                }
            }
            self.buffer_destroy(&mut resources.intermediate);
            self.buffer_destroy(&mut resources.output);
            // SAFETY: as above.
            unsafe {
                self.device.destroy_pipeline_layout(resources.layout, None);
                self.device
                    .destroy_descriptor_pool(resources.descriptor_pool, None);
                self.device
                    .destroy_descriptor_set_layout(resources.descriptors, None);
            }
        }
        // SAFETY: remaining handles belong to this device/instance and are
        // destroyed once, children before parents.
        unsafe {
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            if let Some(messenger) = self.messenger.take() {
                messenger
                    .loader
                    .destroy_debug_utils_messenger(messenger.handle, None);
            }
            self.instance.destroy_instance(None);
        }
        require!(self.validation_errors() == 0);
    }
}
