// SPDX-License-Identifier: AGPL-3.0-only
//! RAII Xlib display connection with the handful of calls the probes need.

use std::ffi::{CStr, c_int, c_uint, c_ulong};
use std::os::fd::RawFd;
use std::ptr::NonNull;

use x11::{xlib, xrandr};

use crate::egl::EglDisplay;
use crate::ximage::Image;

/// An open Xlib connection to `$DISPLAY`; closed on drop.
pub struct XDisplay {
    raw: NonNull<xlib::Display>,
}

/// A visual owned by the Xlib connection that returned it.
///
/// Only [`XDisplay`] creates these, and they are only passed back to Xlib
/// together with that same display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualHandle(pub(crate) *mut xlib::Visual);

/// Size of a window as reported by `XGetWindowAttributes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowGeometry {
    pub width: c_int,
    pub height: c_int,
    pub depth: c_int,
    pub visual: VisualHandle,
}

impl XDisplay {
    /// `XOpenDisplay(NULL)`.
    pub fn open() -> Option<Self> {
        // SAFETY: a null name selects `$DISPLAY`; Xlib returns null on failure.
        NonNull::new(unsafe { xlib::XOpenDisplay(std::ptr::null()) }).map(|raw| Self { raw })
    }

    /// The raw connection, valid for as long as `self` is alive.
    pub fn as_ptr(&self) -> *mut xlib::Display {
        self.raw.as_ptr()
    }

    pub fn root(&self) -> xlib::Window {
        // SAFETY: `raw` is a live connection owned by `self`.
        unsafe { xlib::XDefaultRootWindow(self.as_ptr()) }
    }

    pub fn root_of_screen(&self, screen: c_int) -> xlib::Window {
        // SAFETY: `raw` is live; the screen index came from this display.
        unsafe { xlib::XRootWindow(self.as_ptr(), screen) }
    }

    pub fn default_visual(&self) -> VisualHandle {
        // SAFETY: `raw` is live and screen 0 always exists.
        VisualHandle(unsafe { xlib::XDefaultVisual(self.as_ptr(), 0) })
    }

    /// `XSync(display, False)`.
    pub fn sync(&self) {
        // SAFETY: `raw` is a live connection owned by `self`.
        unsafe { xlib::XSync(self.as_ptr(), xlib::False) };
    }

    pub fn flush(&self) {
        // SAFETY: `raw` is a live connection owned by `self`.
        unsafe { xlib::XFlush(self.as_ptr()) };
    }

    pub fn pending(&self) -> c_int {
        // SAFETY: `raw` is a live connection owned by `self`.
        unsafe { xlib::XPending(self.as_ptr()) }
    }

    pub fn connection_fd(&self) -> RawFd {
        // SAFETY: `raw` is a live connection owned by `self`.
        unsafe { xlib::XConnectionNumber(self.as_ptr()) }
    }

    pub fn next_event(&self) -> xlib::XEvent {
        let mut event = xlib::XEvent { pad: [0; 24] };
        // SAFETY: `raw` is live and `event` is a full-size writable XEvent.
        unsafe { xlib::XNextEvent(self.as_ptr(), &mut event) };
        event
    }

    /// Major opcode of a named extension, if present.
    pub fn query_extension(&self, name: &CStr) -> Option<c_int> {
        let (mut opcode, mut event, mut error) = (0, 0, 0);
        // SAFETY: `raw` is live, `name` is NUL-terminated and the three
        // out-parameters are writable ints.
        let present = unsafe {
            xlib::XQueryExtension(
                self.as_ptr(),
                name.as_ptr(),
                &mut opcode,
                &mut event,
                &mut error,
            )
        };
        (present != 0).then_some(opcode)
    }

    /// `XCreateSimpleWindow` with no border and a zero background pixel.
    pub fn create_simple_window(
        &self,
        parent: xlib::Window,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
    ) -> xlib::Window {
        // SAFETY: `raw` is live; the server validates the parent id.
        unsafe { xlib::XCreateSimpleWindow(self.as_ptr(), parent, x, y, width, height, 0, 0, 0) }
    }

    pub fn map_window(&self, window: xlib::Window) {
        // SAFETY: `raw` is live; the server validates the window id.
        unsafe { xlib::XMapWindow(self.as_ptr(), window) };
    }

    pub fn destroy_window(&self, window: xlib::Window) {
        // SAFETY: `raw` is live; the server validates the window id.
        unsafe { xlib::XDestroyWindow(self.as_ptr(), window) };
    }

    pub fn window_geometry(&self, window: xlib::Window) -> Option<WindowGeometry> {
        let mut attributes = std::mem::MaybeUninit::<xlib::XWindowAttributes>::zeroed();
        // SAFETY: `raw` is live and `attributes` is a writable, zero-initialized
        // XWindowAttributes (all-zero is a valid value for this plain C struct).
        let attributes = unsafe {
            if xlib::XGetWindowAttributes(self.as_ptr(), window, attributes.as_mut_ptr()) == 0 {
                return None;
            }
            attributes.assume_init()
        };
        Some(WindowGeometry {
            width: attributes.width,
            height: attributes.height,
            depth: attributes.depth,
            visual: VisualHandle(attributes.visual),
        })
    }

    pub fn create_pixmap(
        &self,
        drawable: xlib::Drawable,
        width: c_uint,
        height: c_uint,
    ) -> xlib::Pixmap {
        // SAFETY: `raw` is live; the server validates the drawable id.
        unsafe { xlib::XCreatePixmap(self.as_ptr(), drawable, width, height, 24) }
    }

    pub fn free_pixmap(&self, pixmap: xlib::Pixmap) {
        // SAFETY: `raw` is live; the server validates the pixmap id.
        unsafe { xlib::XFreePixmap(self.as_ptr(), pixmap) };
    }

    /// `XGetImage` of the drawable's top-left `width`×`height`, all planes, ZPixmap.
    pub fn get_image(
        &self,
        drawable: xlib::Drawable,
        width: c_uint,
        height: c_uint,
    ) -> Option<Image> {
        // SAFETY: `raw` is live; Xlib returns null or an image it allocated.
        let image = unsafe {
            xlib::XGetImage(
                self.as_ptr(),
                drawable,
                0,
                0,
                width,
                height,
                c_ulong::MAX,
                xlib::ZPixmap,
            )
        };
        // SAFETY: a non-null result is a valid XImage whose ownership moves here.
        NonNull::new(image).map(|image| unsafe { Image::from_owned(image) })
    }

    /// `XRRSetScreenSize` on the default root window.
    pub fn set_screen_size(&self, width: c_int, height: c_int, mm_width: c_int, mm_height: c_int) {
        // SAFETY: `raw` is live; the server validates the request.
        unsafe {
            xrandr::XRRSetScreenSize(
                self.as_ptr(),
                self.root(),
                width,
                height,
                mm_width,
                mm_height,
            )
        };
    }

    /// Resizes the screen like the probes do: 96 DPI millimetres, then `XSync`.
    pub fn resize_screen(&self, width: u32, height: u32) {
        self.set_screen_size(
            width as c_int,
            height as c_int,
            (width * 254 / 960) as c_int,
            (height * 254 / 960) as c_int,
        );
        self.sync();
    }

    /// Initializes EGL on this X11 display (`eglGetDisplay` + `eglInitialize`).
    pub fn egl(&self) -> Option<EglDisplay<'_>> {
        // SAFETY: `raw` is a live Xlib display and the returned value borrows
        // `self`, so the connection outlives the EGL display.
        unsafe { EglDisplay::initialize(None, self.as_ptr().cast()) }
    }
}

impl Drop for XDisplay {
    fn drop(&mut self) {
        // SAFETY: `raw` was returned by `XOpenDisplay` and is closed once.
        unsafe { xlib::XCloseDisplay(self.as_ptr()) };
    }
}
