// SPDX-License-Identifier: AGPL-3.0-only
//! Present extension requests and completion events through libXpresent.

use std::ffi::c_int;

use x11::xlib;
use x11::xpresent::{self, XPresentCompleteNotifyEvent};

use crate::xdisplay::XDisplay;

// The `x11` crate declares these entry points without linking libXpresent.
#[link(name = "Xpresent")]
unsafe extern "C" {}

/// `PresentCompleteNotify` event type.
const PRESENT_COMPLETE_NOTIFY: c_int = 1;
/// `PresentCompleteNotifyMask`.
const PRESENT_COMPLETE_NOTIFY_MASK: u32 = 2;
/// `PresentCompleteKindPixmap`.
pub const COMPLETE_KIND_PIXMAP: u8 = 0;
/// `PresentCompleteModeCopy`.
pub const COMPLETE_MODE_COPY: u8 = 0;

/// Major opcode of the Present extension, if the server has it.
pub fn query_extension(display: &XDisplay) -> Option<c_int> {
    let (mut opcode, mut event, mut error) = (0, 0, 0);
    // SAFETY: the display is live and the out-parameters are writable ints.
    let present = unsafe {
        xpresent::XPresentQueryExtension(display.as_ptr(), &mut opcode, &mut event, &mut error)
    };
    (present != 0).then_some(opcode)
}

/// Subscribes a window to completion events; returns the event id.
pub fn select_complete_notify(display: &XDisplay, window: xlib::Window) -> xlib::XID {
    // SAFETY: the display is live; the server validates the window id.
    unsafe { xpresent::XPresentSelectInput(display.as_ptr(), window, PRESENT_COMPLETE_NOTIFY_MASK) }
}

pub fn free_input(display: &XDisplay, window: xlib::Window, event_id: xlib::XID) {
    // SAFETY: the display is live; the server validates both ids.
    unsafe { xpresent::XPresentFreeInput(display.as_ptr(), window, event_id) };
}

/// `PresentNotifyMSC` with divisor and remainder zero.
pub fn notify_msc(display: &XDisplay, window: xlib::Window, serial: u32, target_msc: u64) {
    // SAFETY: the display is live; the server validates the window id.
    unsafe { xpresent::XPresentNotifyMSC(display.as_ptr(), window, serial, target_msc, 0, 0) };
}

/// Copy-presents a whole pixmap at `target_msc` without regions or fences.
pub fn present_pixmap(
    display: &XDisplay,
    window: xlib::Window,
    pixmap: xlib::Pixmap,
    serial: u32,
    target_msc: u64,
) {
    // SAFETY: the display is live; all optional resources are `None` (0) and
    // the notify list is empty, so no pointer is dereferenced.
    unsafe {
        xpresent::XPresentPixmap(
            display.as_ptr(),
            window,
            pixmap,
            serial,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            target_msc,
            0,
            0,
            std::ptr::null_mut(),
            0,
        )
    };
}

/// Decodes `event` if it is a Present completion for extension `opcode`.
///
/// Other Present generic events are fetched and released like the C probe did.
pub fn complete_event(
    display: &XDisplay,
    event: &mut xlib::XEvent,
    opcode: c_int,
) -> Option<XPresentCompleteNotifyEvent> {
    if event.get_type() != xlib::GenericEvent {
        return None;
    }
    // SAFETY: the type tag selects the generic-event cookie member. Xlib
    // attaches extension data to the cookie, valid until XFreeEventData; a
    // completion payload is a plain XPresentCompleteNotifyEvent copied out
    // before it is released.
    unsafe {
        let cookie = &mut event.generic_event_cookie;
        if cookie.extension != opcode || xlib::XGetEventData(display.as_ptr(), cookie) == 0 {
            return None;
        }
        let complete = (cookie.evtype == PRESENT_COMPLETE_NOTIFY)
            .then(|| cookie.data.cast::<XPresentCompleteNotifyEvent>().read());
        xlib::XFreeEventData(display.as_ptr(), cookie);
        complete
    }
}
