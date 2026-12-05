// SPDX-License-Identifier: AGPL-3.0-only
//! Loader entry: the exported `bpaneModuleData`, module setup and `Probe`.

use crate::xorg::{FALSE, TRUE};
use crate::{preinit, surface, sys};
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_int, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, Ordering};

const DRIVER_NAME: &CStr = c"bpane";
const DRIVER_VERSION: c_int = 1;

/// Writable static storage whose address is handed to the Xorg loader, exactly
/// like a C module's file-scope records.
#[repr(transparent)]
pub struct LoaderRecord<T>(UnsafeCell<T>);

// SAFETY: Rust never reads, writes or references the contents after
// initialization; only Xorg's main thread does, through the raw address.
unsafe impl<T> Sync for LoaderRecord<T> {}

static VERSION: LoaderRecord<sys::XF86ModuleVersionInfo> =
    LoaderRecord(UnsafeCell::new(sys::XF86ModuleVersionInfo {
        modname: DRIVER_NAME.as_ptr(),
        vendor: c"BrowserPane Hermes".as_ptr(),
        _modinfo1_: sys::MODINFOSTRING1,
        _modinfo2_: sys::MODINFOSTRING2,
        xf86version: sys::XORG_VERSION_CURRENT,
        majorversion: 0,
        minorversion: 1,
        patchlevel: 0,
        abiclass: sys::ABI_CLASS_VIDEODRV.as_ptr(),
        abiversion: sys::BP_ABI_VIDEODRV_VERSION,
        moduleclass: sys::MOD_CLASS_VIDEODRV.as_ptr(),
        checksum: [0; 4],
    }));

static DRIVER: LoaderRecord<sys::DriverRec> = LoaderRecord(UnsafeCell::new(sys::DriverRec {
    driverVersion: DRIVER_VERSION,
    driverName: DRIVER_NAME.as_ptr(),
    Identify: Some(identify),
    Probe: Some(probe),
    AvailableOptions: Some(available_options),
    module: null_mut(),
    refCount: 0,
    driverFunc: Some(driver_func),
    supported_devices: core::ptr::null(),
    PciProbe: None,
    platformProbe: None,
}));

/// The symbol Xorg's loader resolves after opening `bpane_drv.so`.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static bpaneModuleData: LoaderRecord<sys::XF86ModuleData> =
    LoaderRecord(UnsafeCell::new(sys::XF86ModuleData {
        vers: VERSION.0.get(),
        setup: Some(setup),
        teardown: None,
    }));

unsafe extern "C" fn setup(
    module: *mut c_void,
    _options: *mut c_void,
    major: *mut c_int,
    _minor: *mut c_int,
) -> *mut c_void {
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if REGISTERED.swap(true, Ordering::Relaxed) {
        if !major.is_null() {
            // SAFETY: the loader passes a writable error slot or null.
            unsafe { *major = sys::LDR_ONCEONLY as c_int };
        }
        return null_mut();
    }
    // SAFETY: `DRIVER` is static storage for the loader, which copies the record
    // and reads its NUL-terminated name; `module` is the loader's own handle.
    unsafe { sys::xf86AddDriver(DRIVER.0.get(), module, sys::HaveDriverFuncs as c_int) };
    module
}

unsafe extern "C" fn identify(_flags: c_int) {}

unsafe extern "C" fn available_options(_chip: c_int, _bus: c_int) -> *const sys::OptionInfoRec {
    core::ptr::null()
}

unsafe extern "C" fn driver_func(
    _scrn: sys::ScrnInfoPtr,
    op: sys::xorgDriverFuncOp,
    data: *mut c_void,
) -> sys::Bool {
    if op != sys::GET_REQUIRED_HW_INTERFACES {
        return FALSE;
    }
    // SAFETY: for this operation Xorg passes a writable `CARD32` flag word.
    unsafe { *data.cast::<sys::CARD32>() = sys::HW_SKIP_CONSOLE };
    TRUE
}

unsafe extern "C" fn probe(driver: sys::DriverPtr, flags: c_int) -> sys::Bool {
    if flags & sys::PROBE_DETECT as c_int != 0 {
        return FALSE;
    }
    let mut sections: *mut sys::GDevPtr = null_mut();
    // SAFETY: Xorg calls Probe with its registered copy of the driver record.
    // `xf86MatchDevice` returns a malloc'ed list this driver must free; with a
    // count of exactly one, its first element is a valid device section.
    let scrn = unsafe {
        let count = sys::xf86MatchDevice(DRIVER_NAME.as_ptr(), &mut sections);
        if count != 1 {
            sys::free(sections.cast());
            return FALSE;
        }
        let entity = sys::xf86ClaimNoSlot(driver, 0, *sections, TRUE);
        sys::free(sections.cast());
        let scrn = sys::xf86AllocateScreen(driver, 0);
        if scrn.is_null() || entity < 0 {
            return FALSE;
        }
        sys::xf86AddEntityToScreen(scrn, entity);
        scrn
    };
    // SAFETY: `scrn` is the ScrnInfoRec Xorg just allocated for this driver;
    // the strings are static and the callbacks have the bindgen-declared types.
    unsafe {
        (*scrn).driverVersion = DRIVER_VERSION;
        (*scrn).driverName = DRIVER_NAME.as_ptr();
        (*scrn).name = c"BPANE".as_ptr();
        (*scrn).Probe = Some(probe);
        (*scrn).PreInit = Some(preinit::pre_init);
        (*scrn).ScreenInit = Some(surface::screen_init);
        (*scrn).SwitchMode = Some(preinit::switch_mode);
        (*scrn).AdjustFrame = Some(preinit::adjust_frame);
        (*scrn).EnterVT = Some(preinit::enter_vt);
        (*scrn).LeaveVT = Some(preinit::leave_vt);
        (*scrn).FreeScreen = Some(preinit::free_screen);
        (*scrn).ValidMode = Some(preinit::valid_mode);
    }
    TRUE
}
