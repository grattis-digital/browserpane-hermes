// SPDX-License-Identifier: AGPL-3.0-only
//! Present: real copy-present through Xorg on a synthetic 60 Hz clock with
//! bounded timer delivery. No fictitious pageflip, scanout completion or fence.
//! With the opt-in pacer, the lease consumer decides when an event may go.

use crate::screen::Screen;
use crate::state::{self, ScreenPrivate};
use crate::xorg::{self, BAD_ALLOC, SUCCESS};
use crate::{TEST_SOFTWARE, sys};
use bpane_gpu_dummy::pacing::{Pacer, PacingStats};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;
use std::ffi::CString;

/// Events delivered per timer callback. Reentrant notification may queue more
/// work; it must yield to Xorg instead of spinning indefinitely.
const MAX_EVENTS_PER_TICK: usize = 256;

/// Monotonic microseconds, the unit of Present UST.
pub(crate) fn now_us() -> u64 {
    let mut now = sys::timespec::default();
    // SAFETY: `clock_gettime` writes one timespec; on failure the server stops
    // through `FatalError`, which does not return and takes a plain format.
    unsafe {
        if sys::clock_gettime(sys::CLOCK_MONOTONIC as sys::clockid_t, &mut now) != 0 {
            sys::FatalError(c"BPANE_MONOTONIC_CLOCK_FAILED\n".as_ptr());
        }
    }
    (now.tv_sec as u64) * 1_000_000 + (now.tv_nsec / 1000) as u64
}

/// # Safety
/// `crtc` must be the live CRTC created by `randr::init`.
unsafe fn crtc_private<'a>(crtc: sys::RRCrtcPtr) -> Option<&'a ScreenPrivate> {
    // SAFETY: the CRTC's private is the pointer `randr::init` stored, which
    // stays valid until `FreeScreen`, after the CRTC is destroyed.
    unsafe { state::from_private((*crtc).devPrivate) }
}

unsafe extern "C" fn get_crtc(window: sys::WindowPtr) -> sys::RRCrtcPtr {
    // SAFETY: Present passes a live window of this driver's screen.
    let private = unsafe { Screen::from_raw((*window).drawable.pScreen) }.and_then(Screen::private);
    private.map_or(null_mut(), |private| private.state.borrow().crtc)
}

unsafe extern "C" fn get_ust_msc(crtc: sys::RRCrtcPtr, ust: *mut u64, msc: *mut u64) -> c_int {
    // SAFETY: Present passes this driver's CRTC and two writable counters.
    unsafe {
        if let Some(private) = crtc_private(crtc) {
            let (now_ust, now_msc) = private.state.borrow_mut().clock.sample(now_us());
            *ust = now_ust;
            *msc = now_msc;
        }
    }
    SUCCESS
}

unsafe extern "C" fn timer_fired(
    _timer: sys::OsTimerPtr,
    _now: sys::CARD32,
    data: *mut c_void,
) -> sys::CARD32 {
    // SAFETY: `data` is the private given to `TimerSet`; `close` frees the timer
    // before `FreeScreen` releases the private.
    let Some(private) = (unsafe { state::from_private(data) }) else {
        return 0;
    };
    // Deliver only events due at this one sample.
    let sample = now_us();
    for _ in 0..MAX_EVENTS_PER_TICK {
        let due = private.state.borrow_mut().pop_due(sample);
        let Some((id, ust, msc)) = due else {
            break;
        };
        // SAFETY: plain values; no state borrow is held, so Present may reenter
        // `queue_vblank` or `abort_vblank` from inside this call.
        unsafe { sys::present_event_notify(id, ust, msc) };
    }
    let (report, delay) = {
        let mut state = private.state.borrow_mut();
        let report = state.pacer.as_mut().and_then(|pacer| pacer.report(sample));
        (report, state.delay_ms(now_us()))
    };
    if let Some(stats) = report {
        log_stats(private, "interval", stats);
    }
    delay
}

/// One line of pacing counters, cumulative since the consumer attached.
fn log_stats(private: &ScreenPrivate, reason: &str, stats: PacingStats) {
    let crtc = private.state.borrow().crtc;
    // SAFETY: the state's CRTC is null or the live CRTC of this screen.
    let screen = unsafe {
        crtc.as_ref()
            .and_then(|crtc| Screen::from_raw(crtc.pScreen))
    };
    let Some(screen) = screen else {
        return;
    };
    let PacingStats {
        acquired,
        delivered,
        pulled_in,
        held,
        held_us,
        replaced,
        parked,
    } = stats;
    let held_ms = held_us / 1000;
    let text = format!(
        "BPANE_PRESENT_PACING_STATS reason={reason} acquired={acquired} delivered={delivered} \
         pulled_in={pulled_in} held={held} held_ms={held_ms} replaced={replaced} parked={parked}"
    );
    if let Ok(line) = CString::new(text) {
        xorg::log_always(screen.index(), sys::X_INFO, &line);
    }
}

/// Fires the Present timer as soon as a waiting event may go.
fn rearm(private: &ScreenPrivate) {
    let (timer, delay) = {
        let mut state = private.state.borrow_mut();
        (state.timer, state.delay_ms(now_us()))
    };
    // A queued event implies the timer `queue_vblank` created for it.
    if delay == 0 || timer.is_null() {
        return;
    }
    let data = private.as_callback_data();
    // SAFETY: the live timer owned by this state, which `TimerSet` reuses; the
    // callback data outlives it (see `timer_fired`).
    unsafe { sys::TimerSet(timer, 0, delay, Some(timer_fired), data) };
}

/// The lease consumer acquired the frame on the root of `screen`.
pub(crate) fn lease_acquired(screen: Screen) {
    let Some(private) = screen.private() else {
        return;
    };
    {
        let mut state = private.state.borrow_mut();
        let Some(pacer) = state.pacer.as_mut() else {
            return;
        };
        pacer.acquired();
    }
    rearm(private);
}

/// The lease consumer of `screen` is gone: nothing waits for it any more.
pub(crate) fn lease_detached(screen: Screen) {
    let Some(private) = screen.private() else {
        return;
    };
    let stats = {
        let mut state = private.state.borrow_mut();
        state.pacer.as_mut().and_then(Pacer::detached)
    };
    if let Some(stats) = stats {
        log_stats(private, "detached", stats);
        rearm(private);
    }
}

/// The root of `screen` changed.
pub(crate) fn root_damaged(screen: Screen) {
    let Some(private) = screen.private() else {
        return;
    };
    if let Some(pacer) = private.state.borrow_mut().pacer.as_mut() {
        pacer.damaged(now_us());
    }
}

unsafe extern "C" fn queue_vblank(crtc: sys::RRCrtcPtr, id: u64, target: u64) -> sys::Bool {
    // Despite the Bool typedef, Xorg compares this callback with Success (0).
    // SAFETY: Present passes this driver's CRTC.
    let Some(private) = (unsafe { crtc_private(crtc) }) else {
        return BAD_ALLOC;
    };
    let (timer, delay) = {
        let mut state = private.state.borrow_mut();
        if !state.clock.queue(id, target) {
            return BAD_ALLOC;
        }
        (state.timer, state.delay_ms(now_us()))
    };
    // SAFETY: `timer` is null or the live timer owned by this state; the
    // callback data outlives the timer (see `timer_fired`).
    let timer = unsafe {
        sys::TimerSet(
            timer,
            0,
            delay,
            Some(timer_fired),
            private.as_callback_data(),
        )
    };
    let mut state = private.state.borrow_mut();
    state.timer = timer;
    if timer.is_null() {
        state.clock.abort(id);
        return BAD_ALLOC;
    }
    SUCCESS
}

unsafe extern "C" fn abort_vblank(crtc: sys::RRCrtcPtr, id: u64, _target: u64) {
    // SAFETY: Present passes this driver's CRTC.
    let Some(private) = (unsafe { crtc_private(crtc) }) else {
        return;
    };
    let idle_timer = {
        let mut state = private.state.borrow_mut();
        state.clock.abort(id);
        let idle = state.delay_ms(now_us()) == 0;
        Some(state.timer).filter(|timer| idle && !timer.is_null())
    };
    if let Some(timer) = idle_timer {
        // SAFETY: the live timer owned by this state.
        unsafe { sys::TimerCancel(timer) };
    }
}

unsafe extern "C" fn flush(window: sys::WindowPtr) {
    if !TEST_SOFTWARE {
        // SAFETY: Present passes a live window; its screen runs glamor.
        unsafe { sys::glamor_block_handler((*window).drawable.pScreen) };
    }
}

/// The constant Present callback table. Deliberately copy-present only.
pub(crate) fn info() -> sys::present_screen_info_rec {
    sys::present_screen_info_rec {
        version: sys::PRESENT_SCREEN_INFO_VERSION,
        get_crtc: Some(get_crtc),
        get_ust_msc: Some(get_ust_msc),
        queue_vblank: Some(queue_vblank),
        abort_vblank: Some(abort_vblank),
        flush: Some(flush),
        capabilities: 0,
        ..Default::default()
    }
}

pub(crate) fn init(screen: Screen, private: &ScreenPrivate) -> bool {
    // SAFETY: the screen is live and the table lives in the private, which
    // outlives the screen.
    unsafe { sys::present_screen_init(screen.raw(), private.present_info()) != 0 }
}

/// Frees the Present timer so no callback can fire after the screen closes.
pub(crate) fn close(private: &ScreenPrivate) {
    let timer = core::mem::replace(&mut private.state.borrow_mut().timer, null_mut());
    if !timer.is_null() {
        // SAFETY: the live timer owned by this state, freed exactly once.
        unsafe { sys::TimerFree(timer) };
    }
}
