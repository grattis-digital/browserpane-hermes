// SPDX-License-Identifier: AGPL-3.0-only
//! `PreInit` and the remaining `ScrnInfoRec` hooks: fixed 24/32-bit TrueColor
//! configuration and the fail-closed V3D gate. No DRM master, KMS, connector,
//! console, hardware input or software-fallback switch.

use crate::state::{self, ScreenPrivate};
use crate::xorg::{self, FALSE, TRUE, x_bool};
use crate::{RENDER_NODE, TEST_SOFTWARE, config, present, sys};
use bpane_gpu_dummy::clock::PresentClock;
use bpane_gpu_dummy::geometry::geometry;
use bpane_gpu_dummy::pacing::{PARK_AFTER_HOLDS, Pacer};
use bpane_gpu_dummy::policy::{
    AUTO_FULL_RATE_MAX_PIXELS, AUTO_LARGE_MODE_HZ, Refresh, renderer_is_v3d,
};
use core::ffi::{CStr, c_int};
use core::ptr::null_mut;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

const WIDTH: c_int = 1280;
const HEIGHT: c_int = 720;
const REFRESH_HZ: u16 = 60;
const DPI: c_int = 96;
const VIDEO_RAM_KIB: c_int = 65536;

/// Opens a new file description (and so a separate DRM file context) on the
/// fixed render-node alias, read-write, close-on-exec, never through a symlink.
pub(crate) fn open_render_node() -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(sys::O_NOFOLLOW as c_int)
        .open(RENDER_NODE)
}

/// Whether `node` is a DRM render node of the kernel `v3d` driver.
fn is_v3d_render_node(node: &File) -> bool {
    let fd = node.as_raw_fd();
    // SAFETY: `fd` is open for the whole call. libdrm returns null or a version
    // record whose `name` holds `name_len` bytes; it is freed exactly once.
    unsafe {
        if sys::drmGetNodeTypeFromFd(fd) != sys::DRM_NODE_RENDER as c_int {
            return false;
        }
        let version = sys::drmGetVersion(fd);
        if version.is_null() {
            return false;
        }
        let name = (*version).name;
        let supported = (*version).name_len == 3
            && !name.is_null()
            && core::slice::from_raw_parts(name.cast::<u8>(), 3) == b"v3d";
        sys::drmFreeVersion(version);
        supported
    }
}

/// # Safety
/// `scrn` must be the live `ScrnInfoRec` passed to `PreInit`.
unsafe fn init_gpu(scrn: sys::ScrnInfoPtr, private: &ScreenPrivate) -> bool {
    let Ok(node) = open_render_node() else {
        return false;
    };
    let supported = is_v3d_render_node(&node);
    let fd = node.as_raw_fd();
    // Kept for the screen's life: glamor and DRI3 identity checks use it.
    private.state.borrow_mut().render = Some(node);
    if !supported {
        return false;
    }
    // SAFETY: `scrn` is live; `fd` stays open until `FreeScreen`. After
    // `glamor_egl_init` succeeds its EGL context is current on this thread, so
    // libepoxy's dispatch pointer returns null or a static NUL-terminated string.
    unsafe {
        if sys::xf86LoadSubModule(scrn, sys::GLAMOR_EGL_MODULE_NAME.as_ptr()).is_null()
            || sys::glamor_egl_init(scrn, fd) == 0
        {
            return false;
        }
        let Some(get_string) = sys::epoxy_glGetString else {
            return false;
        };
        let renderer = get_string(sys::GL_RENDERER);
        if renderer.is_null() || !renderer_is_v3d(CStr::from_ptr(renderer.cast()).to_bytes()) {
            return false;
        }
        xorg::log((*scrn).scrnIndex, sys::X_INFO, c"BPANE_V3D_EGL_READY");
    }
    true
}

/// # Safety
/// `scrn` must be the live `ScrnInfoRec` passed to `PreInit`.
unsafe fn configure_visual(scrn: sys::ScrnInfoPtr) -> bool {
    let weight = sys::rgb::default();
    let gamma = sys::Gamma::default();
    // SAFETY: `scrn` is live and owned by this driver during PreInit; Xorg set
    // `confScreen` before calling it. The chipset string is static.
    unsafe {
        (*scrn).monitor = (*(*scrn).confScreen).monitor;
        (*scrn).chipset = c"BrowserPane render-node virtual display".as_ptr();
        if sys::xf86SetDepthBpp(scrn, 24, 0, 32, sys::Support32bppFb as c_int) == 0
            || (*scrn).depth != 24
            || (*scrn).bitsPerPixel != 32
        {
            return false;
        }
        if sys::xf86SetWeight(scrn, weight, weight) == 0
            || sys::xf86SetDefaultVisual(scrn, sys::TrueColor as c_int) == 0
            || sys::xf86SetGamma(scrn, gamma) == 0
        {
            return false;
        }
        sys::xf86SetDpi(scrn, DPI, DPI);
        (*scrn).rgbBits = 8;
        (*scrn).virtualX = WIDTH;
        (*scrn).displayWidth = WIDTH;
        (*scrn).virtualY = HEIGHT;
        (*scrn).videoRam = VIDEO_RAM_KIB;
        (*scrn).progClock = TRUE;
        let mode = sys::xf86CVTMode(WIDTH, HEIGHT, f32::from(REFRESH_HZ), TRUE, FALSE);
        if mode.is_null() {
            return false;
        }
        (*mode).next = mode;
        (*mode).prev = mode;
        (*scrn).modes = mode;
        (*scrn).currentMode = mode;
        !sys::xf86LoadSubModule(scrn, c"fb".as_ptr()).is_null()
    }
}

/// The opt-in lab settings, logged; `None` if one is set to an undocumented
/// value, which fails `PreInit` instead of running with a guess.
fn lab_settings(index: c_int) -> Option<(Option<Pacer>, Refresh)> {
    let Ok(refresh) = config::refresh() else {
        let marker =
            c"BPANE_GPU_REFRESH_INVALID: BPANE_GPU_REFRESH_HZ must be auto or a whole rate from 10 to 60";
        xorg::log_always(index, sys::X_ERROR, marker);
        return None;
    };
    let Ok(pacing) = config::pacing() else {
        let marker =
            c"BPANE_PRESENT_PACING_INVALID: pacing must be 0 or 1, its hold time 20 to 500 ms";
        xorg::log_always(index, sys::X_ERROR, marker);
        return None;
    };
    let advertised = match refresh {
        Refresh::Native => None,
        Refresh::Fixed(hz) => Some(format!("advertised_hz={hz}")),
        Refresh::BySize => Some(format!(
            "advertised_hz=auto full_rate_max_pixels={AUTO_FULL_RATE_MAX_PIXELS} \
             large_mode_hz={AUTO_LARGE_MODE_HZ}"
        )),
    };
    if let Some(advertised) = advertised {
        let text = format!("BPANE_GPU_REFRESH {advertised} present_clock_hz={REFRESH_HZ}");
        xorg::log_text(index, sys::X_INFO, text);
    }
    if let Some(pacing) = pacing {
        let hold = pacing.hold_ms();
        let text =
            format!("BPANE_PRESENT_PACING_READY hold_ms={hold} park_after={PARK_AFTER_HOLDS}");
        xorg::log_text(index, sys::X_INFO, text);
    }
    Some((pacing.map(Pacer::new), refresh))
}

pub(crate) unsafe extern "C" fn pre_init(scrn: sys::ScrnInfoPtr, flags: c_int) -> sys::Bool {
    // SAFETY: Xorg passes the live ScrnInfoRec that Probe allocated.
    let (entities, index) = unsafe { ((*scrn).numEntities, (*scrn).scrnIndex) };
    if flags & sys::PROBE_DETECT as c_int != 0 || entities != 1 {
        return FALSE;
    }
    // SAFETY: as above.
    if !unsafe { configure_visual(scrn) } {
        return FALSE;
    }
    let Some(clock) = PresentClock::new(present::now_us(), u32::from(REFRESH_HZ)) else {
        return FALSE;
    };
    let Some((pacer, refresh)) = lab_settings(index) else {
        return FALSE;
    };
    let private = state::install(clock, pacer, refresh);
    // SAFETY: `scrn` is live; `private` was just installed and is released only
    // by `free_screen`, which Xorg also calls when PreInit fails.
    let private = unsafe {
        (*scrn).driverPrivate = private;
        state::from_private(private)
    };
    let Some(private) = private else {
        return FALSE;
    };
    if TEST_SOFTWARE {
        let marker = c"BPANE_TEST_SOFTWARE_ONLY: NOT GPU QUALIFICATION";
        xorg::log(index, sys::X_WARNING, marker);
        return TRUE;
    }
    // SAFETY: `scrn` is the live ScrnInfoRec of this PreInit call.
    if !unsafe { init_gpu(scrn, private) } {
        let marker = c"BPANE_GPU_INIT_FAILED: requires V3D render-node EGL; no software fallback";
        xorg::log_always(index, sys::X_ERROR, marker);
        return FALSE;
    }
    TRUE
}

pub(crate) unsafe extern "C" fn free_screen(scrn: sys::ScrnInfoPtr) {
    // SAFETY: Xorg passes the live ScrnInfoRec. Its private is null or the
    // allocation from `state::install`; `CloseScreen` already freed the Present
    // timer and the lease state, so no callback can carry the pointer any more.
    unsafe {
        let private = core::mem::replace(&mut (*scrn).driverPrivate, null_mut());
        if !private.is_null() {
            state::release(private);
        }
    }
}

pub(crate) unsafe extern "C" fn enter_vt(scrn: sys::ScrnInfoPtr) -> sys::Bool {
    // SAFETY: Xorg passes the live ScrnInfoRec.
    unsafe { (*scrn).vtSema = TRUE };
    TRUE
}

pub(crate) unsafe extern "C" fn leave_vt(scrn: sys::ScrnInfoPtr) {
    // SAFETY: Xorg passes the live ScrnInfoRec.
    unsafe { (*scrn).vtSema = FALSE };
}

pub(crate) unsafe extern "C" fn adjust_frame(_scrn: sys::ScrnInfoPtr, _x: c_int, _y: c_int) {}

pub(crate) unsafe extern "C" fn switch_mode(
    scrn: sys::ScrnInfoPtr,
    mode: sys::DisplayModePtr,
) -> sys::Bool {
    // SAFETY: Xorg passes the live ScrnInfoRec and a live mode record.
    x_bool(unsafe { (*mode).HDisplay == (*scrn).virtualX && (*mode).VDisplay == (*scrn).virtualY })
}

pub(crate) unsafe extern "C" fn valid_mode(
    _scrn: sys::ScrnInfoPtr,
    mode: sys::DisplayModePtr,
    _verbose: sys::Bool,
    _flags: c_int,
) -> sys::ModeStatus {
    // SAFETY: Xorg passes a live mode record.
    let (width, height, flags) = unsafe { ((*mode).HDisplay, (*mode).VDisplay, (*mode).Flags) };
    let in_bounds = match (u32::try_from(width), u32::try_from(height)) {
        (Ok(width), Ok(height)) => geometry(width, height).is_some(),
        _ => false,
    };
    if in_bounds && flags & (sys::V_INTERLACE | sys::V_DBLSCAN) as c_int == 0 {
        sys::MODE_OK
    } else {
        sys::MODE_BAD
    }
}
