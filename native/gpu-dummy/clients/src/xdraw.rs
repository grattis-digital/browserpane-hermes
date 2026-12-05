// SPDX-License-Identifier: AGPL-3.0-only
//! Xlib graphics contexts and XDamage monitoring for the probes.

use std::ffi::{c_int, c_uint, c_ulong};

use x11::xlib;

use crate::ffi::xdamage;
use crate::xdisplay::XDisplay;

/// An Xlib graphics context; freed on drop.
pub struct Gc<'d> {
    display: &'d XDisplay,
    raw: xlib::GC,
}

impl<'d> Gc<'d> {
    /// `XCreateGC(display, drawable, 0, NULL)`.
    pub fn create(display: &'d XDisplay, drawable: xlib::Drawable) -> Self {
        // SAFETY: the display is live; a zero value mask ignores the null values.
        let raw = unsafe { xlib::XCreateGC(display.as_ptr(), drawable, 0, std::ptr::null_mut()) };
        Self { display, raw }
    }

    pub fn set_foreground(&self, color: c_ulong) {
        // SAFETY: display and GC are live for `self`.
        unsafe { xlib::XSetForeground(self.display.as_ptr(), self.raw, color) };
    }

    pub fn disable_graphics_exposures(&self) {
        // SAFETY: display and GC are live for `self`.
        unsafe { xlib::XSetGraphicsExposures(self.display.as_ptr(), self.raw, xlib::False) };
    }

    pub fn fill_rectangle(
        &self,
        drawable: xlib::Drawable,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
    ) {
        // SAFETY: display and GC are live; the server validates the drawable.
        unsafe {
            xlib::XFillRectangle(
                self.display.as_ptr(),
                drawable,
                self.raw,
                x,
                y,
                width,
                height,
            )
        };
    }

    /// Copies a `width`×`height` area within one drawable.
    pub fn copy_area(
        &self,
        drawable: xlib::Drawable,
        source: (c_int, c_int),
        size: (c_uint, c_uint),
        destination: (c_int, c_int),
    ) {
        // SAFETY: display and GC are live; the server validates the drawable.
        unsafe {
            xlib::XCopyArea(
                self.display.as_ptr(),
                drawable,
                drawable,
                self.raw,
                source.0,
                source.1,
                size.0,
                size.1,
                destination.0,
                destination.1,
            )
        };
    }
}

impl Drop for Gc<'_> {
    fn drop(&mut self) {
        // SAFETY: the GC was created on this display and is freed once.
        unsafe { xlib::XFreeGC(self.display.as_ptr(), self.raw) };
    }
}

/// A raw-rectangle XDamage object on one drawable; destroyed on drop.
pub struct DamageMonitor<'d> {
    display: &'d XDisplay,
    damage: c_ulong,
    event_base: c_int,
}

impl<'d> DamageMonitor<'d> {
    /// Returns `None` when XDamage is missing or creation fails.
    pub fn create(display: &'d XDisplay, drawable: xlib::Drawable) -> Option<Self> {
        let (mut event_base, mut error_base) = (0, 0);
        // SAFETY: the display is live and both out-parameters are writable.
        let damage = unsafe {
            if xdamage::XDamageQueryExtension(display.as_ptr(), &mut event_base, &mut error_base)
                == 0
            {
                return None;
            }
            xdamage::XDamageCreate(
                display.as_ptr(),
                drawable,
                xdamage::X_DAMAGE_REPORT_RAW_RECTANGLES,
            )
        };
        (damage != 0).then_some(Self {
            display,
            damage,
            event_base,
        })
    }

    /// `XDamageSubtract(damage, None, None)`: acknowledge everything reported.
    pub fn subtract_all(&self) {
        // SAFETY: the display is live and the damage id belongs to it.
        unsafe { xdamage::XDamageSubtract(self.display.as_ptr(), self.damage, 0, 0) };
    }

    /// The damaged area if `event` is this monitor's `XDamageNotify`.
    ///
    /// # Panics
    ///
    /// Panics if the notification names a different damage object.
    pub fn notified_area(&self, event: &xlib::XEvent) -> Option<xlib::XRectangle> {
        if event.get_type() != self.event_base + xdamage::X_DAMAGE_NOTIFY {
            return None;
        }
        // SAFETY: the event type identifies an XDamageNotifyEvent, which is
        // no larger than XEvent (asserted at compile time) and plain data.
        let notify = unsafe {
            std::ptr::from_ref(event)
                .cast::<xdamage::XDamageNotifyEvent>()
                .read()
        };
        assert!(notify.damage == self.damage);
        Some(notify.area)
    }
}

impl Drop for DamageMonitor<'_> {
    fn drop(&mut self) {
        // SAFETY: the damage object was created on this display, destroyed once.
        unsafe { xdamage::XDamageDestroy(self.display.as_ptr(), self.damage) };
    }
}
