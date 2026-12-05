// SPDX-License-Identifier: AGPL-3.0-only
//! Synthetic EGL draw -> Present -> full-frame MIT-SHM readback, NOT viewer FPS.

use std::ffi::c_uint;

use bpane_gpu_clients::clock::{now_ms, pause_ms};
use bpane_gpu_clients::egl::EglSession;
use bpane_gpu_clients::gles::{GL_NO_ERROR, Gles};
use bpane_gpu_clients::xdisplay::XDisplay;
use bpane_gpu_clients::ximage::ShmImage;
use x11::xlib;

fn expected(frame: u32, band: u32) -> u32 {
    (((frame * 13) % 251 + 1) << 16) | ((band * 31) << 8) | if frame % 2 == 1 { 0x55 } else { 0xaa }
}

fn draw(gl: &Gles, frame: u32) {
    gl.set_scissor_test(true);
    for band in 0..8 {
        let color = expected(frame, band);
        let channel = |shift: u32| ((color >> shift) & 255) as f32 / 255.0;
        gl.scissor(0, band as i32 * 90, 1280, 90);
        gl.clear_color(channel(16), channel(8), channel(0));
        gl.clear_color_buffer();
    }
    gl.set_scissor_test(false);
    gl.finish();
    assert!(gl.error() == GL_NO_ERROR);
}

fn verify(image: &ShmImage<'_>, frame: u32) {
    let (bits_per_pixel, byte_order, bytes_per_line) = image.format();
    assert!(bits_per_pixel == 32 && byte_order == xlib::LSBFirst);
    let bytes = image.bytes();
    for y in 0..720usize {
        let row = &bytes[y * bytes_per_line..y * bytes_per_line + 1280 * 4];
        let color = expected(frame, (719 - y as u32) / 90);
        for pixel in row.chunks_exact(4) {
            let value = u32::from_ne_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
            assert!(value & 0xffffff == color);
        }
    }
}

/// Polls SHM captures until the top band shows `frame`; returns `(read_ms, reads)`.
fn capture(
    image: &mut ShmImage<'_>,
    window: xlib::Window,
    frame: u32,
    rendered: f64,
) -> (f64, u32) {
    let (mut reads, mut read_ms) = (0u32, 0.0f64);
    loop {
        assert!(now_ms() - rendered < 1500.0); // Finite hang guard; no success by timeout.
        let before_read = now_ms();
        assert!(image.capture(window));
        read_ms += now_ms() - before_read;
        reads += 1;
        if image.pixel(0, 0) & 0xffffff == u64::from(expected(frame, 7)) {
            return (read_ms, reads);
        }
        pause_ms(1);
    }
}

pub fn capture_bench(display: &XDisplay, window: xlib::Window, session: &EglSession<'_>) {
    let geometry = display.window_geometry(window);
    assert!(geometry.is_some_and(|geometry| geometry.width == 1280 && geometry.height == 720));
    let geometry = geometry.expect("checked above");
    let mut image = ShmImage::attach(
        display,
        geometry.visual,
        geometry.depth as c_uint,
        1280,
        720,
    );
    // Use a fixed interval to measure work without an idle display-clock wait.
    assert!(session.swap_interval(0));
    print!("{{\"width\":1280,\"height\":720,\"warmup\":10,\"swapInterval\":0,\"samples\":[");
    for frame in 0..70 {
        let start = now_ms();
        draw(session.gl(), frame);
        let rendered = now_ms();
        assert!(session.swap_buffers());
        display.sync();
        let (read_ms, reads) = capture(&mut image, window, frame, rendered);
        let captured = now_ms();
        verify(&image, frame); // Full-frame oracle outside the measured boundary.
        if frame >= 10 {
            print!(
                "{}{{\"drawMs\":{:.4},\"swapCaptureMs\":{:.4},\"readMs\":{:.4},\"reads\":{}}}",
                if frame == 10 { "" } else { "," },
                rendered - start,
                captured - rendered,
                read_ms,
                reads
            );
        }
    }
    println!(
        "],\"pixelErrors\":0,\"scope\":\"synthetic GPU draw to full SHM frame; no Chromium, encoding or viewer\"}}"
    );
}
