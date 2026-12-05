// SPDX-License-Identifier: AGPL-3.0-only
//! libXdamage entry points; the `x11` crate has no XDamage module.

use std::ffi::{c_int, c_ulong};
use std::mem::{offset_of, size_of};

use x11::xlib::{Bool, Display, Drawable, Time, XEvent, XRectangle};

pub(crate) const X_DAMAGE_NOTIFY: c_int = 0;
pub(crate) const X_DAMAGE_REPORT_RAW_RECTANGLES: c_int = 0;

/// `XDamageNotifyEvent` from `Xdamage.h`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct XDamageNotifyEvent {
    pub kind: c_int,
    pub serial: c_ulong,
    pub send_event: Bool,
    pub display: *mut Display,
    pub drawable: Drawable,
    pub damage: c_ulong,
    pub level: c_int,
    pub more: Bool,
    pub timestamp: Time,
    pub area: XRectangle,
    pub geometry: XRectangle,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<XDamageNotifyEvent>() == 80);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(offset_of!(XDamageNotifyEvent, damage) == 40);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(offset_of!(XDamageNotifyEvent, area) == 64);
const _: () = assert!(size_of::<XDamageNotifyEvent>() <= size_of::<XEvent>());

#[link(name = "Xdamage")]
unsafe extern "C" {
    pub(crate) fn XDamageQueryExtension(
        display: *mut Display,
        event_base: *mut c_int,
        error_base: *mut c_int,
    ) -> Bool;
    pub(crate) fn XDamageCreate(display: *mut Display, drawable: Drawable, level: c_int)
    -> c_ulong;
    pub(crate) fn XDamageSubtract(
        display: *mut Display,
        damage: c_ulong,
        repair: c_ulong,
        parts: c_ulong,
    );
    pub(crate) fn XDamageDestroy(display: *mut Display, damage: c_ulong);
}
