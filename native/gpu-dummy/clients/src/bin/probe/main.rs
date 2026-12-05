// SPDX-License-Identifier: AGPL-3.0-only
//! Real X11 protocol/pixel oracle. Software fixture is not a GPU performance test.

mod present;
mod randr;

use std::ffi::{c_int, c_ulong};
use std::sync::atomic::{AtomicI32, Ordering};

use bpane_gpu_clients::xdisplay::XDisplay;
use bpane_gpu_clients::xdraw::Gc;
use bpane_gpu_clients::ximage::ShmImage;
use x11::xlib;

/// Verifies every pixel of a drawable through GetImage and then MIT-SHM.
fn pixels(display: &XDisplay, drawable: xlib::Drawable, width: u32, height: u32, color: c_ulong) {
    let image = display
        .get_image(drawable, width, height)
        .expect("XGetImage");
    for y in 0..height {
        for x in 0..width {
            let actual = image.pixel(x, y) & 0xffffff;
            if actual != color {
                eprintln!(
                    "GetImage {width}x{height} ({x},{y}): got {actual:06x} expected {color:06x}"
                );
                std::process::abort();
            }
        }
    }
    drop(image);
    let mut shared = ShmImage::attach(display, display.default_visual(), 24, width, height);
    assert!(shared.capture(drawable));
    for y in 0..height {
        for x in 0..width {
            assert!(shared.pixel(x, y) & 0xffffff == color);
        }
    }
}

fn scroll_pixels(display: &XDisplay, root: xlib::Window) {
    let window = display.create_simple_window(root, 0, 0, 128, 128);
    display.map_window(window);
    let gc = Gc::create(display, window);
    gc.disable_graphics_exposures();
    for band in 0..16 {
        gc.set_foreground(0x010101 * band);
        gc.fill_rectangle(window, 0, band as c_int * 8, 128, 8);
    }
    gc.copy_area(window, (0, 32), (128, 96), (0, 0));
    gc.set_foreground(0xaabbcc);
    gc.fill_rectangle(window, 0, 96, 128, 32);
    let image = display.get_image(window, 128, 128).expect("XGetImage");
    for y in 0..128 {
        for x in 0..128 {
            let expected = if y < 96 {
                0x010101 * c_ulong::from((y + 32) / 8)
            } else {
                0xaabbcc
            };
            assert!(image.pixel(x, y) & 0xffffff == expected);
        }
    }
    drop(image);
    drop(gc);
    display.destroy_window(window);
}

static EXPECTED_ERROR: AtomicI32 = AtomicI32::new(0);

unsafe extern "C" fn capture_error(
    _display: *mut xlib::Display,
    error: *mut xlib::XErrorEvent,
) -> c_int {
    // SAFETY: Xlib passes a valid error event for the duration of the call.
    EXPECTED_ERROR.store(
        c_int::from(unsafe { (*error).error_code }),
        Ordering::SeqCst,
    );
    0
}

/// An out-of-range size must raise an X error and leave the geometry alone.
fn reject_size(display: &XDisplay, root: xlib::Window, width: c_int, height: c_int) {
    let before = display.window_geometry(root).expect("XGetWindowAttributes");
    // SAFETY: the handler is a valid `extern "C"` function for the whole
    // process lifetime; the previous handler is restored below.
    let previous = unsafe { xlib::XSetErrorHandler(Some(capture_error)) };
    EXPECTED_ERROR.store(0, Ordering::SeqCst);
    display.set_screen_size(width, height, 300, 200);
    display.sync();
    // SAFETY: `previous` is the handler Xlib returned above (or its default).
    unsafe { xlib::XSetErrorHandler(previous) };
    assert!(EXPECTED_ERROR.load(Ordering::SeqCst) != 0);
    let after = display.window_geometry(root).expect("XGetWindowAttributes");
    assert!(before.width == after.width && before.height == after.height);
}

fn main() {
    bpane_gpu_clients::process::restore_default_sigpipe();
    let display = XDisplay::open();
    assert!(display.is_some(), "dpy");
    let display = display.expect("checked above");
    let root = display.root();
    let gc = Gc::create(&display, root);
    let survivor = display.create_simple_window(root, 32, 32, 64, 64);
    display.map_window(survivor);
    let sizes = [
        (1280, 720),
        (1365, 767),
        (960, 640),
        (1360, 768),
        (1280, 720),
    ];
    for (index, (width, height)) in sizes.into_iter().enumerate() {
        eprintln!("checking resize {width}x{height}");
        randr::resize(&display, root, width, height);
        let color = if index % 2 == 1 { 0xff00ff } else { 0x00ff00 };
        gc.set_foreground(color);
        gc.fill_rectangle(root, 0, 0, width, height);
        gc.fill_rectangle(survivor, 0, 0, 64, 64);
        display.sync();
        pixels(&display, root, width, height, color);
        eprintln!("checking Present {width}x{height}");
        present::present(&display, root);
        scroll_pixels(&display, root);
    }
    reject_size(&display, root, 8192, 8192);
    reject_size(&display, root, 31, 720);
    display.destroy_window(survivor);
    drop(gc);
    drop(display);
    println!("exact_geometry=passed getimage=passed mit_shm=passed present=passed");
    println!("live_window_resize=passed overlap_scroll=passed rejected_resize_unchanged=passed");
}
