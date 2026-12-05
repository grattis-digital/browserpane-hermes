// SPDX-License-Identifier: AGPL-3.0-only
//! `ScreenInit` and the wrapped `CreateScreenResources`/`CloseScreen` hooks: an
//! fb screen whose root is a glamor GPU pixmap (CPU pixels in the fixture).

use crate::root::replace_root;
use crate::screen::Screen;
use crate::state::{PixelBuffer, ScreenPrivate};
use crate::xorg::{FALSE, TRUE, x_bool};
use crate::{TEST_SOFTWARE, dri3, lease, present, randr, sys};
use bpane_gpu_dummy::geometry::geometry;
use core::ffi::{c_char, c_int, c_ulong};
use core::ptr::null_mut;

const BITS_PER_RGB: c_int = 8;
const BITS_PER_PIXEL: c_int = 32;

/// Allocates the fixture's CPU framebuffer; null for the GPU driver.
fn test_pixels(
    private: &ScreenPrivate,
    width: c_int,
    height: c_int,
) -> Option<*mut core::ffi::c_void> {
    if !TEST_SOFTWARE {
        return Some(null_mut());
    }
    let (_, bytes) = geometry(u32::try_from(width).ok()?, u32::try_from(height).ok()?)?;
    let pixels = PixelBuffer::zeroed(usize::try_from(bytes).ok()?)?;
    let address = pixels.as_ptr();
    private.state.borrow_mut().test_pixels = Some(pixels);
    Some(address)
}

/// # Safety
/// `scrn` must be the live `ScrnInfoRec` of `screen` during `ScreenInit`.
unsafe fn init_framebuffer(
    screen: Screen,
    private: &ScreenPrivate,
    scrn: sys::ScrnInfoPtr,
) -> bool {
    // SAFETY: plain field reads of the live ScrnInfoRec configured by PreInit.
    let (depth, width, height) = unsafe { ((*scrn).depth, (*scrn).virtualX, (*scrn).virtualY) };
    // SAFETY: mi visual setup has no pointer arguments and runs during ScreenInit.
    let visuals = unsafe {
        sys::miClearVisualTypes();
        let mask = sys::miGetDefaultVisualMask(depth);
        sys::miSetVisualTypes(depth, mask, BITS_PER_RGB, sys::TrueColor as c_int) != 0
            && sys::miSetPixmapDepths() != 0
    };
    if !visuals {
        return false;
    }
    let Some(pixels) = test_pixels(private, width, height) else {
        return false;
    };
    // SAFETY: `pixels` is null or a zeroed buffer of exactly width*height*4 bytes
    // that outlives the screen; `fb` was loaded by PreInit. `visuals` holds
    // `numVisuals` records after fbScreenInit succeeds.
    unsafe {
        let (dpi_x, dpi_y, stride) = ((*scrn).xDpi, (*scrn).yDpi, (*scrn).displayWidth);
        let raw = screen.raw();
        if sys::fbScreenInit(
            raw,
            pixels,
            width,
            height,
            dpi_x,
            dpi_y,
            stride,
            BITS_PER_PIXEL,
        ) == 0
        {
            return false;
        }
        let (offset, mask) = ((*scrn).offset, (*scrn).mask);
        for index in 0..usize::try_from((*raw).numVisuals).unwrap_or(0) {
            let visual = (*raw).visuals.add(index);
            if (c_int::from((*visual).class) | sys::DynamicClass as c_int)
                != sys::DirectColor as c_int
            {
                continue;
            }
            (*visual).offsetRed = offset.red as c_int;
            (*visual).offsetGreen = offset.green as c_int;
            (*visual).offsetBlue = offset.blue as c_int;
            (*visual).redMask = c_ulong::from(mask.red);
            (*visual).greenMask = c_ulong::from(mask.green);
            (*visual).blueMask = c_ulong::from(mask.blue);
        }
        sys::fbPictureInit(raw, null_mut(), 0) != 0
    }
}

/// Glamor on the EGL screen from PreInit, with this driver's own DRI3 hooks.
fn init_acceleration(screen: Screen, private: &ScreenPrivate) -> bool {
    if TEST_SOFTWARE {
        return true;
    }
    // SAFETY: the screen is live and PreInit's `glamor_egl_init` succeeded for
    // its ScrnInfoRec, which is the precondition of `GLAMOR_USE_EGL_SCREEN`.
    let glamor = unsafe {
        sys::glamor_init(
            screen.raw(),
            sys::GLAMOR_USE_EGL_SCREEN | sys::GLAMOR_NO_DRI3,
        ) != 0
            && sys::glamor_supports_pixmap_import_export(screen.raw()) != 0
    };
    glamor && dri3::init(screen, private)
}

/// # Safety
/// `scrn` must be the live `ScrnInfoRec` of `screen` during `ScreenInit`.
unsafe fn finish(screen: Screen, private: &ScreenPrivate, scrn: sys::ScrnInfoPtr) -> bool {
    let raw = screen.raw();
    // SAFETY: the screen is live and fully initialized by fb/mi at this point;
    // the saved hooks are restored by `close_screen` before the chain continues.
    unsafe {
        sys::xf86SetBlackWhitePixels(raw);
        sys::xf86SetBackingStore(raw);
        if sys::miDCInitialize(raw, sys::xf86GetPointerScreenFuncs().cast()) == 0
            || sys::fbCreateDefColormap(raw) == 0
        {
            return false;
        }
        (*raw).SaveScreen = Some(save_screen);
        {
            let mut state = private.state.borrow_mut();
            state.resources = (*raw).CreateScreenResources;
            state.close = (*raw).CloseScreen;
        }
        (*raw).CreateScreenResources = Some(create_resources);
        (*raw).CloseScreen = Some(close_screen);
        (*scrn).vtSema = TRUE;
    }
    true
}

pub(crate) unsafe extern "C" fn screen_init(
    raw: sys::ScreenPtr,
    _argc: c_int,
    _argv: *mut *mut c_char,
) -> sys::Bool {
    // SAFETY: Xorg calls ScreenInit with the live ScreenRec of the ScrnInfoRec
    // that PreInit accepted, on its main thread.
    let Some(screen) = (unsafe { Screen::from_raw(raw) }) else {
        return FALSE;
    };
    let (Some(private), scrn) = (screen.private(), screen.scrn()) else {
        return FALSE;
    };
    // SAFETY: `scrn` is this screen's live ScrnInfoRec for all three steps.
    x_bool(unsafe {
        init_framebuffer(screen, private, scrn)
            && init_acceleration(screen, private)
            && randr::init(screen, private)
            && present::init(screen, private)
            && finish(screen, private, scrn)
    })
}

unsafe extern "C" fn save_screen(_screen: sys::ScreenPtr, _mode: c_int) -> sys::Bool {
    TRUE
}

unsafe extern "C" fn create_resources(raw: sys::ScreenPtr) -> sys::Bool {
    // SAFETY: Xorg calls the hook this driver installed with its live screen.
    let Some(screen) = (unsafe { Screen::from_raw(raw) }) else {
        return FALSE;
    };
    let Some(private) = screen.private() else {
        return FALSE;
    };
    let wrapped = private.state.borrow().resources;
    // SAFETY: standard Xorg unwrap/call/rewrap on the live screen; no state
    // borrow is held while the wrapped hook runs.
    let created = unsafe {
        (*raw).CreateScreenResources = wrapped;
        let created = wrapped.is_some_and(|create| create(raw) != 0);
        private.state.borrow_mut().resources = (*raw).CreateScreenResources;
        (*raw).CreateScreenResources = Some(create_resources);
        created
    };
    let resized = created
        && screen
            .size()
            .is_some_and(|(width, height)| replace_root(screen, width, height));
    x_bool(resized && lease::init(screen))
}

unsafe extern "C" fn close_screen(raw: sys::ScreenPtr) -> sys::Bool {
    // SAFETY: Xorg calls the hook this driver installed with its live screen.
    let Some(screen) = (unsafe { Screen::from_raw(raw) }) else {
        return FALSE;
    };
    let Some(private) = screen.private() else {
        return FALSE;
    };
    lease::close(screen);
    present::close(private);
    let (resources, close) = {
        let state = private.state.borrow();
        (state.resources, state.close)
    };
    // SAFETY: restores the hooks saved by `finish` on the live screen, then
    // continues the CloseScreen chain exactly once.
    unsafe {
        (*raw).CreateScreenResources = resources;
        (*raw).CloseScreen = close;
        (*screen.scrn()).vtSema = FALSE;
        close.map_or(FALSE, |next| next(raw))
    }
}
