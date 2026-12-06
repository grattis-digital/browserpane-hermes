// SPDX-License-Identifier: AGPL-3.0-only
//! The `BPANE-GPU-LEASE` X extension: exact-size, native-endian requests from
//! one local client at a time. The wire format lives in the core crate.

use super::copy::{self, ExportFds};
use super::{CaptureCell, from_callback_data, reset};
use crate::xorg::{BAD_ACCESS, BAD_ALLOC, BAD_LENGTH, BAD_REQUEST, BAD_VALUE, SUCCESS, TRUE};
use crate::{present, sys};
use bpane_gpu_dummy::lease_wire::{
    LeaseReply, LeaseRequest, NAME, QUERY_SLOTS, REPLY_SIZE, REQUEST_SIZE, REQUEST_UNITS, opcode,
    status,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};
use std::os::fd::{AsRawFd, IntoRawFd};

/// This DDX supports exactly one screen. No worker shares Xorg's EGL context.
static ACTIVE: AtomicPtr<CaptureCell> = AtomicPtr::new(null_mut());

unsafe extern "C" fn client_state(
    _list: *mut sys::CallbackListPtr,
    closure: *mut c_void,
    data: *mut c_void,
) {
    // SAFETY: the closure is the capture registered with this callback and
    // `ClientStateCallback` passes a live `NewClientInfoRec`.
    let (capture, client) = unsafe {
        let Some(capture) = from_callback_data(closure) else {
            return;
        };
        (capture, (*data.cast::<sys::NewClientInfoRec>()).client)
    };
    // SAFETY: the client record is live during its own state callback.
    let state = unsafe { (*client).clientState() };
    let leaving = state == sys::ClientStateGone || state == sys::ClientStateRetained;
    if leaving && client == capture.borrow().owner {
        reset(capture);
        let screen = capture.borrow().screen;
        present::lease_detached(screen);
    }
}

/// # Safety
/// `client` must be the live client whose request is being dispatched.
unsafe fn acquire(client: sys::ClientPtr, capture: &CaptureCell, reply: &mut LeaseReply) -> c_int {
    if !capture.borrow().supported {
        reply.status = status::UNAVAILABLE;
        return SUCCESS;
    }
    let Some(token) = capture.borrow_mut().pool.begin() else {
        reply.status = status::BUSY;
        return SUCCESS;
    };
    [reply.slot, reply.lease, reply.generation] = token;
    let mut fds = ExportFds::default();
    let mut sent = copy::export(capture, reply, &mut fds);
    if sent {
        for fd in fds.iter_mut().take(usize::from(reply.nfd)) {
            let Some(owned) = fd.take() else {
                sent = false;
                break;
            };
            // SAFETY: the client is live. On success Xtrans owns the queued
            // descriptor (`do_close`), so it is released here, not closed.
            unsafe {
                if sys::WriteFdToClient(client, owned.as_raw_fd(), TRUE) < 0 {
                    sys::MarkClientException(client);
                    sent = false;
                    break;
                }
            }
            let _queued = owned.into_raw_fd();
        }
    }
    // Descriptors not transferred are closed here; queued ones belong to Xtrans.
    drop(fds);
    let mut capture = capture.borrow_mut();
    if !sent {
        capture.pool.release(token);
        return BAD_ALLOC;
    }
    capture.owner = client;
    capture.pool.commit(token);
    let screen = capture.screen;
    drop(capture);
    // The snapshot is taken: a Present event waiting for it may replace the root.
    present::lease_acquired(screen);
    SUCCESS
}

unsafe extern "C" fn dispatch(client: sys::ClientPtr) -> c_int {
    // SAFETY: `ACTIVE` is null or the capture registered by `register`, which
    // `unregister` clears before the capture is freed. Xorg passes a live
    // client whose request buffer holds `req_len` 4-byte units.
    let (capture, request) = unsafe {
        let Some(capture) = ACTIVE.load(Ordering::Relaxed).as_ref() else {
            return BAD_ACCESS;
        };
        if (*client).local() == 0 || (*client).swapped() != 0 {
            return BAD_ACCESS;
        }
        if (*client).req_len != REQUEST_UNITS {
            return BAD_LENGTH;
        }
        let bytes = core::slice::from_raw_parts((*client).requestBuffer.cast::<u8>(), REQUEST_SIZE);
        let Some(request) = LeaseRequest::parse(bytes) else {
            return BAD_LENGTH;
        };
        (capture, request)
    };
    if request.minor > opcode::RELEASE {
        return BAD_REQUEST;
    }
    if request.minor != opcode::RELEASE && request.token() != [0; 3] {
        return BAD_VALUE;
    }
    let owner = capture.borrow().owner;
    if request.minor != opcode::QUERY && !owner.is_null() && owner != client {
        return BAD_ACCESS;
    }
    // SAFETY: plain field read of the live client.
    let sequence = unsafe { (*client).sequence } as u16;
    let mut reply = LeaseReply::new(sys::X_Reply as u8, sequence);
    match request.minor {
        // Additive query capability: old drivers report zero and cannot run video
        // concurrently with both tile snapshots. Frame and release ABI is unchanged.
        opcode::QUERY => reply.reserved[0] = QUERY_SLOTS,
        opcode::ACQUIRE => {
            // SAFETY: `client` is the live client of this request.
            let result = unsafe { acquire(client, capture, &mut reply) };
            if result != SUCCESS {
                return result;
            }
        }
        _ => {
            if owner != client || !capture.borrow_mut().pool.release(request.token()) {
                return BAD_VALUE;
            }
        }
    }
    let bytes = reply.to_bytes();
    // SAFETY: the client is live and `bytes` holds exactly `REPLY_SIZE` bytes,
    // which Xorg copies into the client's output buffer.
    unsafe { sys::WriteToClient(client, REPLY_SIZE as c_int, bytes.as_ptr().cast()) };
    SUCCESS
}

/// Registers the extension and the client-state callback for `capture`.
///
/// # Safety
/// `capture` must be the allocation leaked by `lease::init`, and `unregister`
/// must be called before it is freed.
pub(super) unsafe fn register(capture: *const CaptureCell) -> bool {
    let data = capture.cast_mut().cast::<c_void>();
    // SAFETY: the name is a static NUL-terminated string; `ClientStateCallback`
    // is the server's callback list; the handlers have the declared C types.
    unsafe {
        if !ACTIVE.load(Ordering::Relaxed).is_null()
            || !sys::CheckExtension(NAME.as_ptr()).is_null()
        {
            return false;
        }
        let clients = &raw mut sys::ClientStateCallback;
        if sys::AddCallback(clients, Some(client_state), data) == 0 {
            return false;
        }
        let handler = Some(dispatch as unsafe extern "C" fn(sys::ClientPtr) -> c_int);
        let minor = Some(sys::StandardMinorOpcode as unsafe extern "C" fn(sys::ClientPtr) -> _);
        if sys::AddExtension(NAME.as_ptr(), 0, 0, handler, handler, None, minor).is_null() {
            sys::DeleteCallback(clients, Some(client_state), data);
            return false;
        }
    }
    ACTIVE.store(capture.cast_mut(), Ordering::Relaxed);
    true
}

/// Stops dispatching to `capture`. The extension entry itself stays registered
/// for the server's life and answers `BadAccess` once no capture is active.
pub(super) fn unregister(capture: *const CaptureCell) {
    if ACTIVE.load(Ordering::Relaxed).cast_const() != capture {
        return;
    }
    let data = capture.cast_mut().cast::<c_void>();
    // SAFETY: removes exactly the callback/closure pair added by `register`.
    unsafe { sys::DeleteCallback(&raw mut sys::ClientStateCallback, Some(client_state), data) };
    ACTIVE.store(null_mut(), Ordering::Relaxed);
}
