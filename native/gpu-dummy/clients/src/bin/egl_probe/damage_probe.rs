// SPDX-License-Identifier: AGPL-3.0-only
//! Finite producer-metadata oracle. Pixel reads verify results AFTER collecting
//! damage; they never choose the submitted rectangles. Not a speed benchmark.

use std::ffi::c_ulong;

use bpane_gpu_clients::clock::pause_ms;
use bpane_gpu_clients::egl::EglSession;
use bpane_gpu_clients::gles::{GL_NO_ERROR, Gles};
use bpane_gpu_clients::xdisplay::XDisplay;
use bpane_gpu_clients::xdraw::DamageMonitor;
use x11::xlib;

const WIDTH: i32 = 1280;
const HEIGHT: i32 = 720;
const LEFT: i32 = 32;
const TOP: i32 = 96;
const SIDE: i32 = 24;

fn draw(gl: &Gles, marker: bool) {
    gl.set_scissor_test(false);
    gl.clear_color(0.0, 0.0, 0.0);
    gl.clear_color_buffer();
    gl.set_scissor_test(true);
    gl.scissor(LEFT, HEIGHT - TOP - SIDE, SIDE, SIDE);
    gl.clear_color(
        f32::from(u8::from(marker)),
        f32::from(u8::from(!marker)),
        0.0,
    );
    gl.clear_color_buffer();
    gl.set_scissor_test(false);
    assert!(gl.error() == GL_NO_ERROR);
}

fn pixels_match(display: &XDisplay, window: xlib::Window, marker: bool) -> bool {
    let image = display
        .get_image(window, WIDTH as u32, HEIGHT as u32)
        .expect("XGetImage");
    let mut valid = true;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let inside = (LEFT..LEFT + SIDE).contains(&x) && (TOP..TOP + SIDE).contains(&y);
            let marked: c_ulong = if marker { 0xff0000 } else { 0x00ff00 };
            let expected = if inside { marked } else { 0 };
            let actual = image.pixel(x as u32, y as u32) & 0xffffff;
            if actual != expected {
                if valid {
                    eprintln!(
                        "damage_pixel_mismatch x={x} y={y} actual={actual:06x} expected={expected:06x}"
                    );
                }
                valid = false;
            }
        }
    }
    valid
}

fn discard(display: &XDisplay, damage: &DamageMonitor<'_>) {
    damage.subtract_all();
    display.sync();
    let mut count = 0u32;
    while display.pending() != 0 {
        display.next_event();
        count += 1;
        assert!(count <= 4096);
    }
}

/// Bounding box and count of the non-empty damage rectangles of one swap.
struct Observed {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    rectangles: u32,
}

/// Present may be asynchronous. This bounded collection is deliberately
/// slower than a frame and precedes every pixel verification read.
fn collect(display: &XDisplay, damage: &DamageMonitor<'_>) -> Observed {
    let mut seen = Observed {
        left: WIDTH,
        top: HEIGHT,
        right: 0,
        bottom: 0,
        rectangles: 0,
    };
    let mut events = 0u32;
    for _attempt in 0..20 {
        pause_ms(10);
        display.sync();
        while display.pending() != 0 {
            let event = display.next_event();
            events += 1;
            assert!(events <= 4096);
            let Some(area) = damage.notified_area(&event) else {
                continue;
            };
            if area.width == 0 || area.height == 0 {
                continue;
            }
            let (x, y) = (i32::from(area.x), i32::from(area.y));
            seen.left = seen.left.min(x);
            seen.top = seen.top.min(y);
            seen.right = seen.right.max(x + i32::from(area.width));
            seen.bottom = seen.bottom.max(y + i32::from(area.height));
            seen.rectangles += 1;
        }
    }
    seen
}

pub fn damage_probe(display: &XDisplay, window: xlib::Window, session: &EglSession<'_>) {
    let gl = session.gl();
    let extensions = session.display().extensions();
    assert!(extensions.is_some_and(|list| list.contains("EGL_KHR_swap_buffers_with_damage")));
    // No VNC viewer drives the idle server's MSC clock in this network-free
    // fixture. Do not schedule swaps on an unrelated future display tick.
    assert!(session.swap_interval(0));
    let damage = DamageMonitor::create(display, display.root());
    assert!(damage.is_some(), "XDamageQueryExtension && damage");
    let damage = damage.expect("checked above");
    // Seed a complete, valid surface. A damaged swap still requires a fully
    // valid back buffer; do not confuse surface damage with buffer repair.
    draw(gl, false);
    assert!(session.swap_buffers());
    assert!(session.wait_client() && session.wait_native());
    pause_ms(200);
    assert!(pixels_match(display, window, false));
    discard(display, &damage);
    print!(
        "{{\"width\":{WIDTH},\"height\":{HEIGHT},\"swapInterval\":0,\"submitted\":[{LEFT},{TOP},{SIDE},{SIDE}],\"renderer\":\"{}\",\"samples\":[",
        gl.renderer().unwrap_or_else(|| "(null)".to_owned())
    );
    for frame in 0..6 {
        let marker = (frame + 1) % 2 == 1;
        draw(gl, marker); // Complete buffer, identical pixels outside the marker.
        let rectangle = [LEFT, HEIGHT - TOP - SIDE, SIDE, SIDE];
        assert!(if frame < 3 {
            session.swap_buffers()
        } else {
            session.swap_buffers_with_damage(rectangle)
        });
        assert!(session.wait_client() && session.wait_native());
        let seen = collect(display, &damage);
        assert!(seen.rectangles != 0 && seen.left <= LEFT && seen.top <= TOP);
        assert!(seen.right >= LEFT + SIDE && seen.bottom >= TOP + SIDE);
        assert!(seen.left >= 0 && seen.top >= 0 && seen.right <= WIDTH && seen.bottom <= HEIGHT);
        assert!(pixels_match(display, window, marker));
        print!(
            "{}{{\"mode\":\"{}\",\"rectangles\":{},\"observedBounds\":[{},{},{},{}],\"pixelErrors\":0}}",
            if frame == 0 { "" } else { "," },
            if frame < 3 { "swap" } else { "swapWithDamage" },
            seen.rectangles,
            seen.left,
            seen.top,
            seen.right - seen.left,
            seen.bottom - seen.top
        );
        discard(display, &damage);
    }
    println!("]}}");
}
