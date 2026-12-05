// SPDX-License-Identifier: AGPL-3.0-only
//! DMA-BUF import of a leased frame into GLES and exact CPU pixel oracles.

use std::os::fd::AsRawFd;

use crate::egl::{
    EGL_DMA_BUF_PLANE_KEYS, EGL_HEIGHT, EGL_LINUX_DRM_FOURCC_EXT, EGL_NONE, EGL_WIDTH, FenceWait,
};
use crate::gles::{
    GL_FRAMEBUFFER_COMPLETE, GL_NEAREST, GL_NO_ERROR, GL_TEXTURE_MAG_FILTER, GL_TEXTURE_MIN_FILTER,
    Gles,
};

use super::{GlImport, LeaseFrame, LeaseGpu};

fn import_attributes(frame: &LeaseFrame) -> Vec<i32> {
    let wire = &frame.wire;
    let mut attributes = vec![
        EGL_WIDTH,
        wire.width as i32,
        EGL_HEIGHT,
        wire.height as i32,
        EGL_LINUX_DRM_FOURCC_EXT,
        wire.fourcc as i32,
    ];
    // As in the C client: an all-ones modifier means no modifier keys.
    let keys = if wire.modifier == u64::MAX { 3 } else { 5 };
    let planes = (wire.planes as usize).min(4);
    for (plane, plane_keys) in EGL_DMA_BUF_PLANE_KEYS.iter().enumerate().take(planes) {
        let descriptor = frame.descriptor(plane).map_or(-1, |fd| fd.as_raw_fd());
        let values = [
            descriptor,
            wire.offsets[plane] as i32,
            wire.strides[plane] as i32,
            wire.modifier as u32 as i32,
            (wire.modifier >> 32) as i32,
        ];
        for (key, value) in plane_keys.iter().zip(values).take(keys) {
            attributes.extend([*key, value]);
        }
    }
    attributes.push(EGL_NONE);
    attributes
}

impl LeaseGpu {
    /// Imports the frame as an EGL image, waits for the producer fence on the
    /// GPU side and attaches the texture to a framebuffer for readback.
    ///
    /// # Panics
    ///
    /// Panics (aborting the probe) if any import step fails.
    pub fn import(&self, frame: &mut LeaseFrame) {
        let (display, gl) = (self.display(), self.gl());
        let planes = (frame.wire.planes as usize).min(4);
        let image = display.create_dma_buf_image(&import_attributes(frame));
        if image.is_none() {
            eprintln!(
                "DMA-BUF import failed EGL={:x} format={:x} modifier={:x}",
                display.last_error(),
                frame.wire.fourcc,
                frame.wire.modifier
            );
        }
        let image = image.expect("frame->image != EGL_NO_IMAGE_KHR");
        for plane in 0..planes {
            drop(frame.take_descriptor(plane));
        }
        // EGL owns the imported sync_file descriptor from here on.
        let fence = frame
            .take_descriptor(planes)
            .expect("producer fence descriptor");
        assert!(display.wait_native_fence(fence) == FenceWait::Completed);
        let texture = gl.gen_texture();
        gl.bind_texture_2d(texture);
        gl.egl_image_target_texture_2d(image);
        gl.tex_parameter_2d(GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        gl.tex_parameter_2d(GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        let framebuffer = gl.gen_framebuffer();
        gl.bind_framebuffer(framebuffer);
        gl.framebuffer_color_texture_2d(texture);
        assert!(gl.framebuffer_status() == GL_FRAMEBUFFER_COMPLETE && gl.error() == GL_NO_ERROR);
        frame.gl = Some(GlImport {
            image,
            texture,
            framebuffer,
        });
    }

    /// Destroys the GLES objects created by [`LeaseGpu::import`].
    ///
    /// # Panics
    ///
    /// Panics if the frame was not imported or EGL rejects the image.
    pub fn destroy(&self, frame: &mut LeaseFrame) {
        let import = frame.gl.take().expect("frame imported into GLES");
        self.gl().delete_framebuffer(import.framebuffer);
        self.gl().delete_texture(import.texture);
        assert!(self.display().destroy_image(import.image));
    }
}

/// Reads the whole imported frame back as RGBA8 (rows bottom-up as GL returns them).
///
/// # Panics
///
/// Panics if the frame was not imported or GL reports an error.
pub fn read_frame_rgba(gl: &Gles, frame: &LeaseFrame) -> Vec<u8> {
    let (width, height) = (frame.wire.width, frame.wire.height);
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    gl.bind_framebuffer(frame.framebuffer());
    gl.read_pixels_rgba(width, height, &mut pixels);
    assert!(gl.error() == GL_NO_ERROR);
    pixels
}

/// `0xRRGGBB` of pixel `index` in an RGBA8 readback.
pub fn rgb_at(pixels: &[u8], index: usize) -> u32 {
    let pixel = &pixels[index * 4..index * 4 + 3];
    (u32::from(pixel[0]) << 16) | (u32::from(pixel[1]) << 8) | u32::from(pixel[2])
}

/// Requires a uniform `background` with a 24×24 `patch` at (4, 8).
///
/// # Panics
///
/// Aborts the probe on the first mismatching pixel.
pub fn lease_pixels(gl: &Gles, frame: &LeaseFrame, background: u32, patch: u32) {
    let (width, height) = (frame.wire.width, frame.wire.height);
    assert!((32..=1920).contains(&width) && (32..=1080).contains(&height));
    let pixels = read_frame_rgba(gl, frame);
    for y in 0..height {
        for x in 0..width {
            let inside = (4..28).contains(&x) && (8..32).contains(&y);
            let expected = if inside { patch } else { background };
            let actual = rgb_at(&pixels, (y * width + x) as usize);
            if actual != expected {
                eprintln!("lease pixel {x},{y} got={actual:06x} expected={expected:06x}");
                std::process::abort();
            }
        }
    }
}
