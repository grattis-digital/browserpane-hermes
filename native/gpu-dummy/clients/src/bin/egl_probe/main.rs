// SPDX-License-Identifier: AGPL-3.0-only
//! Hardware-only X11 EGL swap/readback oracle, not a Chromium or speed benchmark.

mod capture_bench;
mod damage_probe;
mod window;

use std::ffi::c_ulong;

use bpane_gpu_clients::clock::pause_ms;
use bpane_gpu_clients::egl::EglSession;
use bpane_gpu_clients::gles::GL_NO_ERROR;
use bpane_gpu_clients::xdisplay::XDisplay;
use x11::xlib;

fn matches(display: &XDisplay, window: xlib::Window, expected: c_ulong) -> bool {
    let image = display.get_image(window, 128, 128).expect("XGetImage");
    (0..128).all(|y| (0..128).all(|x| image.pixel(x, y) & 0xffffff == expected))
}

fn verify(display: &XDisplay, window: xlib::Window, expected: c_ulong) {
    // Swap can enqueue a future MSC. GetImage alone does not wait for it.
    for _attempt in 0..100 {
        if matches(display, window, expected) {
            return;
        }
        pause_ms(5);
    }
    eprintln!("BPANE_EGL_PIXEL_DEADLINE");
    std::process::abort();
}

/// `dlopen("libGLESv2.so.2")` only: catches packaging omissions at build time.
fn check_runtime() {
    // SAFETY: the library name is a NUL-terminated literal; the handle is
    // closed immediately and nothing from the library is called.
    unsafe {
        let library = libc::dlopen(
            c"libGLESv2.so.2".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        assert!(!library.is_null());
        assert!(libc::dlclose(library) == 0);
    }
    println!("gles_runtime=available hardware=not_checked");
}

fn swap_frames(display: &XDisplay, window: xlib::Window, session: &EglSession<'_>) {
    let gl = session.gl();
    for frame in 0..12 {
        let magenta = frame % 2 == 1;
        let (on, off) = (f32::from(u8::from(magenta)), f32::from(u8::from(!magenta)));
        gl.clear_color(on, off, on);
        gl.clear_color_buffer();
        assert!(gl.error() == GL_NO_ERROR);
        assert!(session.swap_buffers());
        // This test intentionally waits. It verifies completed GPU pixels, not
        // a zero-copy pipeline or an asynchronous performance measurement.
        assert!(session.wait_client());
        assert!(session.wait_native());
        display.sync();
        verify(display, window, if magenta { 0xff00ff } else { 0x00ff00 });
    }
}

fn main() {
    bpane_gpu_clients::process::restore_default_sigpipe();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let only = |flag: &str| arguments.len() == 1 && arguments[0] == flag;
    if only("--check-runtime") {
        return check_runtime();
    }
    let (benchmark, damage_test) = (only("--benchmark"), only("--damage-test"));
    assert!(arguments.is_empty() || benchmark || damage_test);
    let display = XDisplay::open();
    assert!(display.is_some(), "display");
    let display = display.expect("checked above");
    assert!(display.query_extension(c"DRI3").is_some());
    let large = benchmark || damage_test;
    let (width, height) = if large { (1280, 720) } else { (128, 128) };
    let target = window::EglWindow::create(&display, width, height);
    let session = target.session();
    let renderer = session.gl().renderer();
    assert!(
        renderer
            .as_deref()
            .is_some_and(|name| name.contains("V3D") && !name.contains("llvmpipe"))
    );
    assert!(session.swap_interval(1));
    session.gl().viewport(width as i32, height as i32);
    if benchmark {
        capture_bench::capture_bench(&display, target.window(), session);
    }
    if damage_test {
        damage_probe::damage_probe(&display, target.window(), session);
    }
    if !large {
        swap_frames(&display, target.window(), session);
    }
    drop(target);
    drop(display);
    if !large {
        println!("v3d_x11_egl_swap_pixels=passed chromium_dma_buf_and_performance=not_qualified");
    }
}
