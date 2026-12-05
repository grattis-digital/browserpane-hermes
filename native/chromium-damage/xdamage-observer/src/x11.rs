// SPDX-License-Identifier: BSD-3-Clause
//! Minimal hand-declared Xlib/XDamage bindings behind a narrow safe wrapper.
//!
//! Prototypes and the two event layouts are transcribed from libx11 1.8.4
//! `X11/Xlib.h` and libxdamage 1.1.6 `X11/extensions/Xdamage.h`, and the sizes
//! and offsets asserted below were compared with those headers in the Debian
//! build image. `XWindowAttributes` is deliberately not declared: the root size
//! comes from `XGetGeometry`, which only writes scalars.
use crate::record::Area;
use std::{
    ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong},
    mem::offset_of,
    ptr::NonNull,
};

/// An X resource identifier (`XID`): windows, drawables and damage objects.
pub(crate) type Xid = c_ulong;

const NONE: Xid = 0;
const FALSE: c_int = 0;
const DAMAGE_NOTIFY: c_int = 0;
const DAMAGE_REPORT_RAW_RECTANGLES: c_int = 0;

/// Opaque Xlib `Display`.
#[repr(C)]
struct RawDisplay {
    _opaque: [u8; 0],
}

/// Xlib `XDamageNotifyEvent`. Only `kind`, `damage` and `area` are read; the
/// other fields exist to reproduce the C layout.
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct DamageNotifyEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut RawDisplay,
    drawable: Xid,
    damage: Xid,
    level: c_int,
    more: c_int,
    timestamp: c_ulong,
    area: Area,
    geometry: Area,
}

/// Xlib `XEvent`: a union whose `long pad[24]` member fixes its size.
#[repr(C)]
#[allow(dead_code)]
union RawEvent {
    kind: c_int,
    damage: DamageNotifyEvent,
    pad: [c_long; 24],
}

const _: () = {
    assert!(size_of::<c_long>() == 8);
    assert!(size_of::<RawEvent>() == 192 && align_of::<RawEvent>() == 8);
    assert!(size_of::<DamageNotifyEvent>() == 80);
    assert!(offset_of!(DamageNotifyEvent, damage) == 40);
    assert!(offset_of!(DamageNotifyEvent, timestamp) == 56);
    assert!(offset_of!(DamageNotifyEvent, area) == 64);
    assert!(offset_of!(DamageNotifyEvent, geometry) == 72);
    assert!(size_of::<Area>() == 8 && offset_of!(Area, width) == 4);
};

#[link(name = "X11")]
unsafe extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut RawDisplay;
    fn XCloseDisplay(display: *mut RawDisplay) -> c_int;
    fn XDefaultRootWindow(display: *mut RawDisplay) -> Xid;
    fn XConnectionNumber(display: *mut RawDisplay) -> c_int;
    fn XGetGeometry(
        display: *mut RawDisplay,
        drawable: Xid,
        root: *mut Xid,
        x: *mut c_int,
        y: *mut c_int,
        width: *mut c_uint,
        height: *mut c_uint,
        border_width: *mut c_uint,
        depth: *mut c_uint,
    ) -> c_int;
    fn XSync(display: *mut RawDisplay, discard: c_int) -> c_int;
    fn XPending(display: *mut RawDisplay) -> c_int;
    fn XNextEvent(display: *mut RawDisplay, event: *mut RawEvent) -> c_int;
}

#[link(name = "Xdamage")]
unsafe extern "C" {
    fn XDamageQueryExtension(
        display: *mut RawDisplay,
        event_base: *mut c_int,
        error_base: *mut c_int,
    ) -> c_int;
    fn XDamageCreate(display: *mut RawDisplay, drawable: Xid, level: c_int) -> Xid;
    fn XDamageSubtract(display: *mut RawDisplay, damage: Xid, repair: Xid, parts: Xid);
    fn XDamageDestroy(display: *mut RawDisplay, damage: Xid);
}

/// One event copied out of Xlib's queue.
pub(crate) struct Event(RawEvent);

impl Event {
    /// The damage object and rectangle if this is an XDamage notification.
    pub(crate) fn damage(&self, event_base: c_int) -> Option<(Xid, Area)> {
        // SAFETY: the union was zero-initialized and then filled by Xlib, and
        // every X event starts with its `int` type.
        if unsafe { self.0.kind } != event_base + DAMAGE_NOTIFY {
            return None;
        }
        // SAFETY: the type just identified an `XDamageNotifyEvent`, whose
        // fields are plain integers and a pointer that is never dereferenced.
        let notify = unsafe { self.0.damage };
        Some((notify.damage, notify.area))
    }
}

/// An owned Xlib connection. The pointer keeps it on the opening thread, so
/// Xlib is never entered concurrently.
pub(crate) struct Display {
    raw: NonNull<RawDisplay>,
}

impl Display {
    pub(crate) fn open(name: &CStr) -> Option<Self> {
        // SAFETY: `name` is a live NUL-terminated string that Xlib copies.
        let raw = unsafe { XOpenDisplay(name.as_ptr()) };
        NonNull::new(raw).map(|raw| Self { raw })
    }

    fn raw(&self) -> *mut RawDisplay {
        self.raw.as_ptr()
    }

    /// The XDamage event base, or `None` without the extension.
    pub(crate) fn damage_event_base(&self) -> Option<c_int> {
        let (mut event_base, mut error_base) = (0, 0);
        // SAFETY: live display; Xlib writes one `int` through each pointer.
        let present =
            unsafe { XDamageQueryExtension(self.raw(), &mut event_base, &mut error_base) };
        (present != 0).then_some(event_base)
    }

    pub(crate) fn root(&self) -> Xid {
        // SAFETY: live display; the call only reads the connection setup.
        unsafe { XDefaultRootWindow(self.raw()) }
    }

    pub(crate) fn connection(&self) -> c_int {
        // SAFETY: live display; the call only reads the connection setup.
        unsafe { XConnectionNumber(self.raw()) }
    }

    /// Current width and height of `drawable` as reported by the server.
    pub(crate) fn size(&self, drawable: Xid) -> Option<(c_uint, c_uint)> {
        let (mut root, mut x, mut y) = (NONE, 0, 0);
        let (mut width, mut height, mut border, mut depth) = (0, 0, 0, 0);
        // SAFETY: live display and one writable scalar of the declared type
        // for each of the seven results. A bad drawable is an X protocol
        // error, which Xlib reports by exiting, not undefined behaviour.
        let status = unsafe {
            XGetGeometry(
                self.raw(),
                drawable,
                &mut root,
                &mut x,
                &mut y,
                &mut width,
                &mut height,
                &mut border,
                &mut depth,
            )
        };
        (status != 0).then_some((width, height))
    }

    /// Starts raw-rectangle damage reporting; `None` if no object was created.
    pub(crate) fn watch_damage(&self, drawable: Xid) -> Option<Xid> {
        // SAFETY: live display; identifiers are checked by the server.
        let damage = unsafe { XDamageCreate(self.raw(), drawable, DAMAGE_REPORT_RAW_RECTANGLES) };
        (damage != NONE).then_some(damage)
    }

    /// Discards the whole accumulated region of `damage`.
    pub(crate) fn clear_damage(&self, damage: Xid) {
        // SAFETY: live display; identifiers are checked by the server.
        unsafe { XDamageSubtract(self.raw(), damage, NONE, NONE) };
    }

    pub(crate) fn destroy_damage(&self, damage: Xid) {
        // SAFETY: live display; identifiers are checked by the server.
        unsafe { XDamageDestroy(self.raw(), damage) };
    }

    /// Flushes requests and waits until the server has processed them.
    pub(crate) fn sync(&self) {
        // SAFETY: live display; queued events are kept, not discarded.
        unsafe { XSync(self.raw(), FALSE) };
    }

    pub(crate) fn pending(&self) -> bool {
        // SAFETY: live display; the call only reads and queues events.
        unsafe { XPending(self.raw()) != 0 }
    }

    pub(crate) fn next_event(&self) -> Event {
        let mut event = RawEvent { pad: [0; 24] };
        // SAFETY: live display and an exclusively borrowed buffer with the
        // full size and alignment of Xlib's `XEvent`.
        unsafe { XNextEvent(self.raw(), &mut event) };
        Event(event)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: the display is live and is closed exactly once, here.
        unsafe { XCloseDisplay(self.raw()) };
    }
}
