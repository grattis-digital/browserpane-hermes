// SPDX-License-Identifier: AGPL-3.0-only
//! Default-off GPU frame-lease capture state: three snapshot pixmaps, per-slot
//! damage accumulated by the Rust pool, and the extension that hands them out.

mod buffer;
mod copy;
mod extension;
mod tiled;
mod v3d_uapi;

use crate::screen::{Screen, pixmap_size};
use crate::xorg::{self, TRUE};
use crate::{TEST_SOFTWARE, config, present, sys};
use bpane_gpu_dummy::lease::{Pool, SLOTS};
use core::cell::RefCell;
use core::ffi::c_void;
use core::ptr::{null, null_mut};

/// Capture state for the driver's single screen. Borrow it only between calls
/// into Xorg: drawing calls report damage back into `damaged`.
pub(crate) struct Capture {
    screen: Screen,
    /// The one client holding leases, or null.
    owner: sys::ClientPtr,
    pool: Pool,
    damage: sys::DamagePtr,
    /// Whether `damage` is currently registered on a root pixmap. Only a
    /// registered record is ever passed to `DamageUnregister`.
    registered: bool,
    slots: [sys::PixmapPtr; SLOTS],
    supported: bool,
}

pub(crate) type CaptureCell = RefCell<Capture>;

/// # Safety
/// `data` must be null or the pointer `init` leaked, not yet freed by `close`,
/// and `'a` must end before `close` runs.
unsafe fn from_callback_data<'a>(data: *mut c_void) -> Option<&'a CaptureCell> {
    // SAFETY: per the contract this is null or a live CaptureCell.
    unsafe { data.cast::<CaptureCell>().as_ref() }
}

fn of_screen<'a>(screen: Screen) -> Option<&'a CaptureCell> {
    let capture = screen.private()?.state.borrow().capture;
    // SAFETY: the state's pointer is null or the allocation leaked by `init`;
    // `close` clears it before freeing, and callers finish before then.
    unsafe { capture.as_ref() }
}

unsafe extern "C" fn damaged(
    _damage: sys::DamagePtr,
    region: sys::RegionPtr,
    closure: *mut c_void,
) {
    // SAFETY: Damage passes the closure registered by `init` and a live region.
    let (Some(capture), boxes) =
        (unsafe { (from_callback_data(closure), xorg::bounded_boxes(region)) })
    else {
        return;
    };
    let mut capture = capture.borrow_mut();
    for area in boxes {
        let (x1, y1, x2, y2) = (area.x1, area.y1, area.x2, area.y2);
        capture
            .pool
            .damage(x1.into(), y1.into(), x2.into(), y2.into());
    }
    if !boxes.is_empty() {
        present::root_damaged(capture.screen);
    }
}

/// Destroys every snapshot and starts a fresh pool for the current root size.
fn reset(capture: &CaptureCell) {
    let (screen, slots) = {
        let mut capture = capture.borrow_mut();
        let slots = core::mem::replace(&mut capture.slots, [null_mut(); SLOTS]);
        (capture.screen, slots)
    };
    for slot in slots.into_iter().filter(|slot| !slot.is_null()) {
        // SAFETY: each non-null slot is a pixmap this capture created and owns.
        unsafe { screen.destroy_pixmap(slot) };
    }
    let root = screen.root_pixmap();
    let (width, height) = if root.is_null() {
        (0, 0)
    } else {
        // SAFETY: a non-null root pixmap of the live screen is live.
        unsafe { pixmap_size(root) }
    };
    let mut capture = capture.borrow_mut();
    capture.pool = Pool::new();
    capture.supported = capture.pool.resize(width, height);
    capture.owner = null_mut();
}

/// Moves damage tracking to a newly published root pixmap.
///
/// # Safety
/// `root` must be the live pixmap just published as the root of `screen`.
pub(crate) unsafe fn root_replaced(screen: Screen, root: sys::PixmapPtr) {
    let Some(capture) = of_screen(screen) else {
        return;
    };
    let (damage, registered) = {
        let capture = capture.borrow();
        (capture.damage, capture.registered)
    };
    // SAFETY: `root` is live per the contract; `damage` is the live record
    // created by `init` whenever `registered` is set.
    unsafe {
        if registered {
            sys::DamageUnregister(damage);
        }
        let (width, height) = pixmap_size(root);
        {
            let mut capture = capture.borrow_mut();
            capture.supported = capture.pool.resize(width, height);
        }
        if registered {
            sys::DamageRegister(&raw mut (*root).drawable, damage);
        }
    }
}

/// Enables capture when `BPANE_GPU_LEASE=1`. Returns `false` only if it was
/// requested and could not be set up, which fails screen creation.
pub(crate) fn init(screen: Screen) -> bool {
    if !config::lease_enabled() {
        return true;
    }
    let Some(private) = screen.private() else {
        return false;
    };
    if TEST_SOFTWARE || !private.state.borrow().capture.is_null() {
        return false;
    }
    let capture: *const CaptureCell = Box::into_raw(Box::new(RefCell::new(Capture {
        screen,
        owner: null_mut(),
        pool: Pool::new(),
        damage: null_mut(),
        registered: false,
        slots: [null_mut(); SLOTS],
        supported: false,
    })));
    private.state.borrow_mut().capture = capture;
    // SAFETY: just leaked above; `close` is the only place that frees it.
    let cell = unsafe { &*capture };
    reset(cell);
    let data = capture.cast_mut().cast::<c_void>();
    // SAFETY: the screen is live; `data` stays valid until `close` destroys the
    // damage record and unregisters the extension callbacks.
    unsafe {
        let level = sys::DamageReportRawRegion;
        let damage = sys::DamageCreate(Some(damaged), None, level, TRUE, screen.raw(), data);
        cell.borrow_mut().damage = damage;
        if damage.is_null() || !extension::register(capture) {
            close(screen);
            return false;
        }
        sys::DamageSetReportAfterOp(damage, TRUE);
        let root = screen.root_pixmap();
        if root.is_null() {
            close(screen);
            return false;
        }
        sys::DamageRegister(&raw mut (*root).drawable, damage);
        cell.borrow_mut().registered = true;
    }
    let ready = c"BPANE_GPU_LEASE_READY version=1 slots=3 tile=64";
    xorg::log(screen.index(), sys::X_INFO, ready);
    true
}

/// Tears capture down during `CloseScreen`; a no-op when it was never enabled.
pub(crate) fn close(screen: Screen) {
    let Some(private) = screen.private() else {
        return;
    };
    let capture = core::mem::replace(&mut private.state.borrow_mut().capture, null());
    if capture.is_null() {
        return;
    }
    extension::unregister(capture);
    // SAFETY: `capture` is the allocation leaked by `init`. The extension no
    // longer dispatches to it and the damage record is destroyed below before
    // the box is freed, so no callback can observe the freed state.
    unsafe {
        let (damage, registered, slots) = {
            let capture = (*capture).borrow();
            (capture.damage, capture.registered, capture.slots)
        };
        if registered {
            sys::DamageUnregister(damage);
        }
        if !damage.is_null() {
            sys::DamageDestroy(damage);
        }
        for slot in slots.into_iter().filter(|slot| !slot.is_null()) {
            screen.destroy_pixmap(slot);
        }
        drop(Box::from_raw(capture.cast_mut()));
    }
}
