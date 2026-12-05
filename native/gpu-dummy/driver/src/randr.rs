// SPDX-License-Identifier: AGPL-3.0-only
//! RandR: one `DUMMY0` output on one CRTC, origin-only, no rotation, transform
//! or multihead. Resize replaces the root and revalidates the whole window tree.

use crate::root::replace_root;
use crate::screen::Screen;
use crate::state::ScreenPrivate;
use crate::sys;
use crate::xorg::{self, FALSE, TRUE, x_bool};
use bpane_gpu_dummy::policy::{mode_is_supported, screen_size_is_supported};
use core::ffi::{CStr, c_int, c_short};
use core::ptr::null_mut;

const OUTPUT_NAME: &CStr = c"DUMMY0";
const DEFAULT_MODE_NAME: &CStr = c"1280x720";
const DEFAULT_WIDTH: u16 = 1280;
const DEFAULT_HEIGHT: u16 = 720;
const DEFAULT_REFRESH_HZ: u32 = 60;
const MIN_AXIS: u16 = 32;
const MAX_AXIS: u16 = 8192;
const ROTATE_0: sys::Rotation = sys::RR_Rotate_0 as sys::Rotation;

unsafe extern "C" fn get_info(_screen: sys::ScreenPtr, rotations: *mut sys::Rotation) -> sys::Bool {
    // SAFETY: RandR passes a writable rotation mask.
    unsafe { *rotations = ROTATE_0 };
    TRUE
}

/// # Safety
/// `mode` must be a live RandR mode.
unsafe fn mode_ok(screen: Screen, output: sys::RROutputPtr, mode: sys::RRModePtr) -> bool {
    let Some(private) = screen.private() else {
        return false;
    };
    // SAFETY: live per the contract; the wire-layout record is copied out.
    let info = unsafe { (*mode).mode };
    let scan_flags = sys::RR_Interlace | sys::RR_DoubleScan;
    output == private.state.borrow().output
        && mode_is_supported(
            info.width,
            info.height,
            info.hTotal,
            info.vTotal,
            info.dotClock,
            info.modeFlags & scan_flags != 0,
        )
}

unsafe extern "C" fn validate_mode(
    raw: sys::ScreenPtr,
    output: sys::RROutputPtr,
    mode: sys::RRModePtr,
) -> sys::Bool {
    // SAFETY: RandR passes this driver's live screen and a live mode.
    x_bool(unsafe { Screen::from_raw(raw).is_some_and(|screen| mode_ok(screen, output, mode)) })
}

unsafe extern "C" fn crtc_set(
    raw: sys::ScreenPtr,
    crtc: sys::RRCrtcPtr,
    mode: sys::RRModePtr,
    x: c_int,
    y: c_int,
    rotation: sys::Rotation,
    count: c_int,
    outputs: *mut sys::RROutputPtr,
) -> sys::Bool {
    // SAFETY: RandR passes this driver's live screen.
    let Some(screen) = (unsafe { Screen::from_raw(raw) }) else {
        return FALSE;
    };
    let Some(private) = screen.private() else {
        return FALSE;
    };
    let (own_crtc, own_output) = {
        let state = private.state.borrow();
        (state.crtc, state.output)
    };
    if crtc != own_crtc || x != 0 || y != 0 || rotation != ROTATE_0 {
        return FALSE;
    }
    // SAFETY: `outputs` holds `count` entries and `mode` is null or live, as
    // RandR validated before calling; the screen record is live.
    unsafe {
        if mode.is_null() {
            if count != 0 {
                return FALSE;
            }
        } else {
            let info = (*mode).mode;
            if count != 1
                || *outputs != own_output
                || !mode_ok(screen, *outputs, mode)
                || c_int::from(info.width) != c_int::from((*raw).width)
                || c_int::from(info.height) != c_int::from((*raw).height)
            {
                return FALSE;
            }
        }
        sys::RRCrtcNotify(crtc, mode, x, y, rotation, null_mut(), count, outputs)
    }
}

unsafe extern "C" fn set_size(
    raw: sys::ScreenPtr,
    width: sys::CARD16,
    height: sys::CARD16,
    mm_width: sys::CARD32,
    mm_height: sys::CARD32,
) -> sys::Bool {
    // SAFETY: RandR passes this driver's live screen.
    let Some(screen) = (unsafe { Screen::from_raw(raw) }) else {
        return FALSE;
    };
    if !screen_size_is_supported(width, height, mm_width, mm_height) {
        return FALSE;
    }
    let requested = (u32::from(width), u32::from(height));
    if screen.size() != Some(requested) && !replace_root(screen, requested.0, requested.1) {
        return FALSE;
    }
    let scrn = screen.scrn();
    // SAFETY: the screen and its ScrnInfoRec are live. All four values were
    // bounded above (at most 8192 and 32767), so the narrowing casts are exact.
    unsafe {
        // Revalidate the entire window tree, not only the root's region boxes.
        // Otherwise existing GCs keep an empty/stale clip and swallow drawing.
        sys::SetRootClip(raw, sys::ROOT_CLIP_NONE as c_int);
        (*scrn).virtualX = c_int::from(width);
        (*scrn).displayWidth = c_int::from(width);
        (*scrn).virtualY = c_int::from(height);
        (*raw).width = width as c_short;
        (*raw).height = height as c_short;
        (*raw).mmWidth = mm_width as c_short;
        (*raw).mmHeight = mm_height as c_short;
        sys::SetRootClip(raw, sys::ROOT_CLIP_FULL as c_int);
        sys::RRScreenSizeNotify(raw);
    }
    TRUE
}

/// # Safety
/// `crtc` and `output` must be the live objects created by `init`.
unsafe fn publish_default_mode(crtc: sys::RRCrtcPtr, output: sys::RROutputPtr) -> bool {
    let pixels = u32::from(DEFAULT_WIDTH) * u32::from(DEFAULT_HEIGHT);
    let mut info = sys::xRRModeInfo {
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
        hTotal: DEFAULT_WIDTH,
        vTotal: DEFAULT_HEIGHT,
        dotClock: pixels * DEFAULT_REFRESH_HZ,
        nameLength: DEFAULT_MODE_NAME.count_bytes() as sys::CARD16,
        ..Default::default()
    };
    let mut outputs = [output];
    // SAFETY: RandR copies the mode info, the name and both one-element arrays.
    unsafe {
        let mut mode = sys::RRModeGet(&mut info, DEFAULT_MODE_NAME.as_ptr());
        if mode.is_null() {
            return false;
        }
        // RROutputSetModes takes ownership of this reference; it does NOT add
        // one. Releasing it after success would leave the output pointing at a
        // freed mode when the CRTC is disabled or the server shuts down.
        if sys::RROutputSetModes(output, &mut mode, 1, 1) == 0 {
            sys::RRModeDestroy(mode);
            return false;
        }
        sys::RRCrtcNotify(
            crtc,
            mode,
            0,
            0,
            ROTATE_0,
            null_mut(),
            1,
            outputs.as_mut_ptr(),
        ) != 0
    }
}

pub(crate) fn init(screen: Screen, private: &ScreenPrivate) -> bool {
    let raw = screen.raw();
    let data = private.as_callback_data();
    // SAFETY: the screen is live. After RRScreenInit succeeds its RandR private
    // exists; `data` outlives the CRTC and output, which die with the screen.
    let (crtc, output) = unsafe {
        if sys::RRScreenInit(raw) == 0 {
            return false;
        }
        let randr = xorg::rr_screen_private(raw);
        if randr.is_null() {
            return false;
        }
        (*randr).rrGetInfo = Some(get_info);
        (*randr).rrScreenSetSize = Some(set_size);
        (*randr).rrCrtcSet = Some(crtc_set);
        (*randr).rrOutputValidateMode = Some(validate_mode);
        sys::RRScreenSetSizeRange(raw, MIN_AXIS, MIN_AXIS, MAX_AXIS, MAX_AXIS);
        let name_length = OUTPUT_NAME.count_bytes() as c_int;
        (
            sys::RRCrtcCreate(raw, data),
            sys::RROutputCreate(raw, OUTPUT_NAME.as_ptr(), name_length, data),
        )
    };
    {
        let mut state = private.state.borrow_mut();
        state.crtc = crtc;
        state.output = output;
    }
    if crtc.is_null() || output.is_null() {
        return false;
    }
    let mut crtcs = [crtc];
    // SAFETY: both objects were just created for this screen; RandR copies the
    // one-element CRTC array.
    unsafe {
        sys::RRCrtcSetRotations(crtc, ROTATE_0);
        sys::RRCrtcSetTransformSupport(crtc, FALSE);
        sys::RRCrtcGammaSetSize(crtc, 0) != 0
            && sys::RROutputSetCrtcs(output, crtcs.as_mut_ptr(), 1) != 0
            && sys::RROutputSetConnection(output, sys::RR_Connected as sys::CARD8) != 0
            && publish_default_mode(crtc, output)
    }
}
