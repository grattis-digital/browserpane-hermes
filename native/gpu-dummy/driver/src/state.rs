// SPDX-License-Identifier: AGPL-3.0-only
//! Rust-owned per-screen state behind `ScrnInfoRec::driverPrivate`.

use crate::lease::CaptureCell;
use crate::{dri3, present, sys};
use bpane_gpu_dummy::clock::PresentClock;
use bpane_gpu_dummy::pacing::Pacer;
use bpane_gpu_dummy::policy::Refresh;
use core::cell::{RefCell, UnsafeCell};
use core::ffi::c_void;
use core::ptr::{NonNull, null, null_mut};
use std::fs::File;

/// Zeroed CPU framebuffer of the software fixture. Xorg's `fb` layer reads and
/// writes the pixels through the raw pointer; Rust only allocates and frees it.
pub(crate) struct PixelBuffer(NonNull<[u8]>);

impl PixelBuffer {
    pub(crate) fn zeroed(bytes: usize) -> Option<Self> {
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(bytes).ok()?;
        pixels.resize(bytes, 0u8);
        NonNull::new(Box::into_raw(pixels.into_boxed_slice())).map(Self)
    }

    pub(crate) fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr().cast()
    }
}

impl Drop for PixelBuffer {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `Box::into_raw` in `zeroed` and is freed
        // once, in `FreeScreen`, after `CloseScreen` detached the fb layer.
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

/// Mutable driver state. Borrow it only between calls into Xorg.
pub(crate) struct ScreenState {
    /// The server's own render-node file; closed when the screen is freed.
    pub(crate) render: Option<File>,
    /// Frame-lease state, owned by `lease::init`/`lease::close`; usually null.
    pub(crate) capture: *const CaptureCell,
    pub(crate) test_pixels: Option<PixelBuffer>,
    pub(crate) clock: PresentClock,
    /// Paces Present deliveries by the lease consumer; usually `None`.
    pub(crate) pacer: Option<Pacer>,
    /// Refresh advertised instead of each requested mode's own; usually
    /// `Refresh::Native`, which advertises the requested one.
    pub(crate) refresh: Refresh,
    /// Present timer; freed by `CloseScreen` before this state is released.
    pub(crate) timer: sys::OsTimerPtr,
    pub(crate) crtc: sys::RRCrtcPtr,
    pub(crate) output: sys::RROutputPtr,
    pub(crate) close: sys::CloseScreenProcPtr,
    pub(crate) resources: sys::CreateScreenResourcesProcPtr,
}

impl ScreenState {
    /// The next Present event to deliver at `now_us` as `(id, ust, msc)`.
    pub(crate) fn pop_due(&mut self, now_us: u64) -> Option<(u64, u64, u64)> {
        match &mut self.pacer {
            Some(pacer) => pacer.pop_due(&mut self.clock, now_us),
            None => self.clock.pop_due(now_us),
        }
    }

    /// Milliseconds until the Present timer should fire; 0 when none is queued.
    pub(crate) fn delay_ms(&mut self, now_us: u64) -> u32 {
        match &mut self.pacer {
            Some(pacer) => pacer.delay_ms(&mut self.clock, now_us),
            None => self.clock.delay_ms(now_us),
        }
    }
}

/// Everything Xorg reaches through the driver-private pointer.
pub(crate) struct ScreenPrivate {
    pub(crate) state: RefCell<ScreenState>,
    /// Constant callback tables Xorg keeps pointers to for the screen's life.
    /// Rust never reads or writes them after construction.
    present: UnsafeCell<sys::present_screen_info_rec>,
    dri3: sys::dri3_screen_info_rec,
}

impl ScreenPrivate {
    pub(crate) fn present_info(&self) -> *mut sys::present_screen_info_rec {
        self.present.get()
    }

    pub(crate) fn dri3_info(&self) -> *const sys::dri3_screen_info_rec {
        &raw const self.dri3
    }

    /// The opaque pointer handed to Xorg as RandR and timer callback data.
    pub(crate) fn as_callback_data(&self) -> *mut c_void {
        (&raw const *self).cast_mut().cast()
    }
}

/// Allocates the private and returns the pointer for `driverPrivate`.
pub(crate) fn install(clock: PresentClock, pacer: Option<Pacer>, refresh: Refresh) -> *mut c_void {
    let state = ScreenState {
        render: None,
        capture: null(),
        test_pixels: None,
        clock,
        pacer,
        refresh,
        timer: null_mut(),
        crtc: null_mut(),
        output: null_mut(),
        close: None,
        resources: None,
    };
    Box::into_raw(Box::new(ScreenPrivate {
        state: RefCell::new(state),
        present: UnsafeCell::new(present::info()),
        dri3: dri3::info(),
    }))
    .cast()
}

/// # Safety
/// `private` must be null or a pointer from `install` not yet passed to
/// `release`, and `'a` must end before `release` is called for it.
pub(crate) unsafe fn from_private<'a>(private: *mut c_void) -> Option<&'a ScreenPrivate> {
    // SAFETY: per the contract this is null or a live, aligned ScreenPrivate.
    unsafe { private.cast::<ScreenPrivate>().as_ref() }
}

/// # Safety
/// `private` must be a pointer from `install`, released exactly once, after
/// Xorg can no longer call a callback that carries it (timer freed, screen
/// closed).
pub(crate) unsafe fn release(private: *mut c_void) {
    // SAFETY: unique ownership returns to Rust per the contract.
    drop(unsafe { Box::from_raw(private.cast::<ScreenPrivate>()) });
}
