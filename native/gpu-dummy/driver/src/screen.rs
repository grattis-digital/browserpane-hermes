// SPDX-License-Identifier: AGPL-3.0-only
//! Typed access to the one `ScreenRec` this driver serves.

use crate::state::{self, ScreenPrivate};
use crate::sys;
use core::ffi::c_int;
use core::ptr::{NonNull, null_mut};

/// The live screen of the current callback. Constructing one asserts the
/// invariant its safe methods rely on.
#[derive(Clone, Copy)]
pub(crate) struct Screen(NonNull<sys::ScreenRec>);

impl Screen {
    /// # Safety
    /// `raw` must be null or the live `ScreenRec` Xorg created for this driver,
    /// and the value must only be used on Xorg's main thread before that
    /// screen's `CloseScreen` chain has finished.
    pub(crate) unsafe fn from_raw(raw: sys::ScreenPtr) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }

    pub(crate) fn raw(self) -> sys::ScreenPtr {
        self.0.as_ptr()
    }

    fn record(&self) -> &sys::ScreenRec {
        // SAFETY: live per `from_raw`; the shared borrow ends before any call
        // into Xorg that could modify the record.
        unsafe { self.0.as_ref() }
    }

    /// Screen number used as the driver-message index.
    pub(crate) fn index(self) -> c_int {
        self.record().myNum
    }

    /// Current size; `None` only if Xorg holds a negative dimension.
    pub(crate) fn size(self) -> Option<(u32, u32)> {
        let record = self.record();
        Some((
            u32::try_from(record.width).ok()?,
            u32::try_from(record.height).ok()?,
        ))
    }

    pub(crate) fn root_depth(self) -> u8 {
        self.record().rootDepth
    }

    pub(crate) fn root_window(self) -> sys::WindowPtr {
        self.record().root
    }

    pub(crate) fn scrn(self) -> sys::ScrnInfoPtr {
        // SAFETY: the screen is live; Xorg returns its ScrnInfoRec.
        unsafe { sys::xf86ScreenToScrn(self.raw()) }
    }

    /// The driver private installed by `PreInit`, valid until `FreeScreen`.
    pub(crate) fn private<'a>(self) -> Option<&'a ScreenPrivate> {
        let scrn = self.scrn();
        if scrn.is_null() {
            return None;
        }
        // SAFETY: `driverPrivate` of this driver's live ScrnInfoRec is null or the
        // allocation made by `state::install`, which outlives the screen.
        unsafe { state::from_private((*scrn).driverPrivate) }
    }

    pub(crate) fn root_pixmap(self) -> sys::PixmapPtr {
        match self.record().GetScreenPixmap {
            // SAFETY: the screen's own hook, called with the live screen.
            Some(get) => unsafe { get(self.raw()) },
            None => null_mut(),
        }
    }

    /// Creates a root-depth pixmap; null on failure or out-of-range size.
    pub(crate) fn create_pixmap(self, width: u32, height: u32, usage: u32) -> sys::PixmapPtr {
        let (Ok(width), Ok(height), Some(create)) = (
            c_int::try_from(width),
            c_int::try_from(height),
            self.record().CreatePixmap,
        ) else {
            return null_mut();
        };
        // SAFETY: the screen's own hook, called with the live screen.
        unsafe {
            create(
                self.raw(),
                width,
                height,
                c_int::from(self.root_depth()),
                usage,
            )
        }
    }

    /// # Safety
    /// `pixmap` must be a live pixmap of this screen whose reference the caller
    /// owns and gives up here.
    pub(crate) unsafe fn destroy_pixmap(self, pixmap: sys::PixmapPtr) {
        if let Some(destroy) = self.record().DestroyPixmap {
            // SAFETY: the caller owns this reference to a live pixmap.
            unsafe { destroy(pixmap) };
        }
    }
}

/// Width and height of a pixmap.
///
/// # Safety
/// `pixmap` must be a live pixmap.
pub(crate) unsafe fn pixmap_size(pixmap: sys::PixmapPtr) -> (u32, u32) {
    // SAFETY: live per the contract; plain field reads.
    let drawable = unsafe { &(*pixmap).drawable };
    (u32::from(drawable.width), u32::from(drawable.height))
}
