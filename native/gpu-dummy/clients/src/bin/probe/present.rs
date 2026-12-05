// SPDX-License-Identifier: AGPL-3.0-only
//! Timed NotifyMSC and copy-present checks on a small child window.

use std::ffi::c_int;

use bpane_gpu_clients::xdisplay::XDisplay;
use bpane_gpu_clients::xdraw::Gc;
use bpane_gpu_clients::xpresent::{self, COMPLETE_KIND_PIXMAP, COMPLETE_MODE_COPY};
use x11::xlib;
use x11::xpresent::XPresentCompleteNotifyEvent;

/// Waits for the completion event carrying `serial`; aborts after 100 events.
fn completion(display: &XDisplay, opcode: c_int, serial: u32) -> XPresentCompleteNotifyEvent {
    for _attempt in 0..100 {
        if display.pending() == 0 {
            let mut fd = libc::pollfd {
                fd: display.connection_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `fd` is one valid pollfd for the duration of the call.
            assert!(unsafe { libc::poll(&mut fd, 1, 1000) } > 0);
        }
        let mut event = display.next_event();
        if let Some(complete) = xpresent::complete_event(display, &mut event, opcode) {
            if complete.serial_number == serial {
                return complete;
            }
        }
    }
    std::process::abort();
}

pub fn present(display: &XDisplay, root: xlib::Window) {
    let opcode = xpresent::query_extension(display).expect("XPresentQueryExtension");
    let window = display.create_simple_window(root, 0, 0, 64, 64);
    display.map_window(window);
    let subscription = xpresent::select_complete_notify(display, window);
    xpresent::notify_msc(display, window, 1, 0);
    display.flush();
    let first = completion(display, opcode, 1);
    xpresent::notify_msc(display, window, 2, first.msc + 3);
    display.flush();
    let next = completion(display, opcode, 2);
    assert!(next.msc >= first.msc + 3 && next.ust > first.ust);
    assert!(next.ust - first.ust < 500_000); // Broad hang guard, not a latency benchmark.
    let pixmap = display.create_pixmap(root, 64, 64);
    let gc = Gc::create(display, pixmap);
    gc.set_foreground(0x00ff00);
    gc.fill_rectangle(pixmap, 0, 0, 64, 64);
    xpresent::present_pixmap(display, window, pixmap, 3, next.msc + 1);
    display.flush();
    let frame = completion(display, opcode, 3);
    assert!(frame.kind == COMPLETE_KIND_PIXMAP && frame.mode == COMPLETE_MODE_COPY);
    super::pixels(display, window, 64, 64, 0x00ff00);
    xpresent::free_input(display, window, subscription);
    drop(gc);
    display.free_pixmap(pixmap);
    display.destroy_window(window);
    println!(
        "present_delta_us={} copy_present=passed",
        next.ust - first.ust
    );
}
