// SPDX-License-Identifier: AGPL-3.0-only
//! Owned Xlib images: plain `XGetImage` results and MIT-SHM capture buffers.

use std::ffi::{c_int, c_uint, c_ulong};
use std::ptr::NonNull;

use x11::{xlib, xshm};

use crate::xdisplay::{VisualHandle, XDisplay};

// The `x11` crate declares the MIT-SHM entry points without linking libXext,
// and gives `XShmGetImage` a 32-bit plane mask where `<X11/extensions/XShm.h>`
// has `unsigned long`; the corrected prototype is declared here instead.
#[link(name = "Xext")]
unsafe extern "C" {
    fn XShmGetImage(
        display: *mut xlib::Display,
        drawable: xlib::Drawable,
        image: *mut xlib::XImage,
        x: c_int,
        y: c_int,
        plane_mask: c_ulong,
    ) -> xlib::Bool;
}

/// Xlib `AllPlanes`.
const ALL_PLANES: c_ulong = c_ulong::MAX;

/// An `XImage` allocated by Xlib; destroyed on drop.
pub struct Image {
    raw: NonNull<xlib::XImage>,
}

fn pixel(image: NonNull<xlib::XImage>, x: u32, y: u32) -> c_ulong {
    // SAFETY: callers pass a live image; coordinates are bounds-checked here
    // so Xlib's per-format accessor only touches the image's own pixel data.
    unsafe {
        let header = image.as_ref();
        assert!(x < header.width as u32 && y < header.height as u32);
        xlib::XGetPixel(image.as_ptr(), x as c_int, y as c_int)
    }
}

impl Image {
    /// # Safety
    ///
    /// `raw` must be a valid image whose pixel data and structure were
    /// allocated by Xlib, with ownership transferred to the returned value.
    pub(crate) unsafe fn from_owned(raw: NonNull<xlib::XImage>) -> Self {
        Self { raw }
    }

    /// Pixel value at (`x`, `y`).
    ///
    /// # Panics
    ///
    /// Panics if the coordinates are outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> c_ulong {
        pixel(self.raw, x, y)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the image is owned (see `from_owned`) and destroyed once.
        unsafe { xlib::XDestroyImage(self.raw.as_ptr()) };
    }
}

/// A full-drawable MIT-SHM capture image backed by a private SysV segment.
///
/// The segment is marked for removal as soon as both sides are attached, so
/// it cannot outlive the probe.
pub struct ShmImage<'d> {
    display: &'d XDisplay,
    image: NonNull<xlib::XImage>,
    segment: Box<xshm::XShmSegmentInfo>,
    bytes: usize,
}

impl<'d> ShmImage<'d> {
    /// Creates and attaches a ZPixmap capture image.
    ///
    /// # Panics
    ///
    /// Panics (aborting the probe, like the C assertions) if MIT-SHM is
    /// missing or any allocation/attach step fails.
    pub fn attach(
        display: &'d XDisplay,
        visual: VisualHandle,
        depth: c_uint,
        width: c_uint,
        height: c_uint,
    ) -> Self {
        let mut segment = Box::new(xshm::XShmSegmentInfo {
            shmseg: 0,
            shmid: 0,
            shmaddr: std::ptr::null_mut(),
            readOnly: 0,
        });
        // SAFETY: the display is live; `segment` is boxed so the pointer Xlib
        // stores in the image stays valid until `drop` detaches it. Every
        // result is checked before the next step uses it.
        unsafe {
            assert!(xshm::XShmQueryExtension(display.as_ptr()) != 0);
            let image = NonNull::new(xshm::XShmCreateImage(
                display.as_ptr(),
                visual.0,
                depth,
                xlib::ZPixmap,
                std::ptr::null_mut(),
                &mut *segment,
                width,
                height,
            ))
            .expect("XShmCreateImage");
            let bytes = image.as_ref().bytes_per_line as usize * height as usize;
            segment.shmid = libc::shmget(libc::IPC_PRIVATE, bytes, libc::IPC_CREAT | 0o600);
            assert!(segment.shmid >= 0);
            let address = libc::shmat(segment.shmid, std::ptr::null(), 0);
            assert!(address as isize != -1);
            segment.shmaddr = address.cast();
            (*image.as_ptr()).data = segment.shmaddr;
            assert!(xshm::XShmAttach(display.as_ptr(), &mut *segment) != 0);
            display.sync();
            assert!(libc::shmctl(segment.shmid, libc::IPC_RMID, std::ptr::null_mut()) == 0);
            Self {
                display,
                image,
                segment,
                bytes,
            }
        }
    }

    /// `XShmGetImage` of the drawable's origin into this buffer.
    pub fn capture(&mut self, drawable: xlib::Drawable) -> bool {
        // SAFETY: display, image and attached segment are live; the server
        // validates the drawable and writes only into the shared segment.
        unsafe {
            XShmGetImage(
                self.display.as_ptr(),
                drawable,
                self.image.as_ptr(),
                0,
                0,
                ALL_PLANES,
            ) != 0
        }
    }

    /// Pixel value at (`x`, `y`).
    ///
    /// # Panics
    ///
    /// Panics if the coordinates are outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> c_ulong {
        pixel(self.image, x, y)
    }

    /// `(bits_per_pixel, byte_order, bytes_per_line)` of the image format.
    pub fn format(&self) -> (c_int, c_int, usize) {
        // SAFETY: the image is live for `self`.
        let header = unsafe { self.image.as_ref() };
        (
            header.bits_per_pixel,
            header.byte_order,
            header.bytes_per_line as usize,
        )
    }

    /// The captured bytes of the whole shared segment.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `shmaddr` maps `bytes` readable bytes until `drop`; the
        // server only writes during `capture`, which needs `&mut self`.
        unsafe { std::slice::from_raw_parts(self.segment.shmaddr.cast::<u8>(), self.bytes) }
    }
}

impl Drop for ShmImage<'_> {
    fn drop(&mut self) {
        // SAFETY: mirrors the C teardown: detach on the server, unmap locally,
        // then let Xlib free only the image structure (data pointer cleared).
        unsafe {
            xshm::XShmDetach(self.display.as_ptr(), &mut *self.segment);
            self.display.sync();
            libc::shmdt(self.segment.shmaddr.cast());
            (*self.image.as_ptr()).data = std::ptr::null_mut();
            xlib::XDestroyImage(self.image.as_ptr());
        }
    }
}
