// SPDX-License-Identifier: AGPL-3.0-only
//! libxcb's public extension-request API (`xcbext.h`).
//!
//! The `xcb` crate keeps these entry points private, and the lease extension
//! is not part of any generated protocol binding.

use std::cell::UnsafeCell;
use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::mem::{offset_of, size_of};

use xcb::ffi::{xcb_connection_t, xcb_generic_error_t};

pub(crate) const XCB_REQUEST_CHECKED: c_int = 1 << 0;
pub(crate) const XCB_REQUEST_REPLY_FDS: c_int = 1 << 3;

/// `xcb_extension_t`: libxcb caches a process-global id in `global_id`.
#[repr(C)]
pub(crate) struct XcbExtension {
    pub name: *const c_char,
    pub global_id: c_int,
}

/// `xcb_protocol_request_t`.
#[repr(C)]
pub(crate) struct XcbProtocolRequest {
    pub count: usize,
    pub ext: *mut XcbExtension,
    pub opcode: u8,
    pub isvoid: u8,
}

/// `xcb_query_extension_reply_t`.
#[repr(C)]
pub(crate) struct XcbQueryExtensionReply {
    pub response_type: u8,
    pub pad0: u8,
    pub sequence: u16,
    pub length: u32,
    pub present: u8,
    pub major_opcode: u8,
    pub first_event: u8,
    pub first_error: u8,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<XcbExtension>() == 16 && size_of::<XcbProtocolRequest>() == 24);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(offset_of!(XcbProtocolRequest, ext) == 8);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(offset_of!(XcbProtocolRequest, opcode) == 16);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(offset_of!(XcbProtocolRequest, isvoid) == 17);
const _: () = assert!(size_of::<XcbQueryExtensionReply>() == 12);
const _: () = assert!(offset_of!(XcbQueryExtensionReply, present) == 8);

// The `xcb` crate already links libxcb.
unsafe extern "C" {
    pub(crate) fn xcb_get_extension_data(
        connection: *mut xcb_connection_t,
        extension: *mut XcbExtension,
    ) -> *const XcbQueryExtensionReply;
    pub(crate) fn xcb_send_request(
        connection: *mut xcb_connection_t,
        flags: c_int,
        vector: *mut libc::iovec,
        request: *const XcbProtocolRequest,
    ) -> c_uint;
    pub(crate) fn xcb_wait_for_reply(
        connection: *mut xcb_connection_t,
        request: c_uint,
        error: *mut *mut xcb_generic_error_t,
    ) -> *mut c_void;
    pub(crate) fn xcb_get_reply_fds(
        connection: *mut xcb_connection_t,
        reply: *mut c_void,
        reply_size: usize,
    ) -> *mut c_int;
    pub(crate) fn xcb_request_check(
        connection: *mut xcb_connection_t,
        cookie: c_uint,
    ) -> *mut xcb_generic_error_t;
    pub(crate) fn xcb_poll_for_event(connection: *mut xcb_connection_t) -> *mut c_void;
    pub(crate) fn xcb_poll_for_queued_event(connection: *mut xcb_connection_t) -> *mut c_void;
}

/// A process-global extension record; libxcb fills `global_id` under its own lock.
pub(crate) struct ExtensionRecord(UnsafeCell<XcbExtension>);

// SAFETY: the record is only ever handed to libxcb, which serializes its one
// write (`global_id`) with an internal global mutex; Rust never reads it.
unsafe impl Sync for ExtensionRecord {}

impl ExtensionRecord {
    pub(crate) const fn new(name: &'static CStr) -> Self {
        Self(UnsafeCell::new(XcbExtension {
            name: name.as_ptr(),
            global_id: 0,
        }))
    }

    /// The extension's first event code, or `None` if the server lacks it.
    pub(crate) fn query(&'static self, connection: &xcb::Connection) -> Option<u8> {
        // SAFETY: the connection is live and the record is static with a
        // NUL-terminated name; libxcb returns null or a reply it owns for the
        // lifetime of the connection.
        unsafe {
            let info = xcb_get_extension_data(connection.get_raw_conn(), self.0.get());
            (!info.is_null() && (*info).present != 0).then(|| (*info).first_event)
        }
    }

    /// Queues one extension request and returns its sequence number.
    ///
    /// `request` is the whole request including the four header bytes, which
    /// libxcb overwrites with the major opcode, `minor` and the length.
    ///
    /// # Panics
    ///
    /// Panics if the request is not a whole number of four-byte units.
    pub(crate) fn send(
        &'static self,
        connection: &xcb::Connection,
        minor: u8,
        flags: c_int,
        has_reply: bool,
        request: &mut [u8],
    ) -> c_uint {
        assert!(request.len() >= 4 && request.len() % 4 == 0);
        let empty = libc::iovec {
            iov_base: std::ptr::null_mut(),
            iov_len: 0,
        };
        let mut parts = [empty; 4];
        parts[2] = libc::iovec {
            iov_base: request.as_mut_ptr().cast(),
            iov_len: request.len(),
        };
        let protocol = XcbProtocolRequest {
            count: 2,
            ext: self.0.get(),
            opcode: minor,
            isvoid: u8::from(!has_reply),
        };
        // SAFETY: libxcb requires two scratch iovecs before the passed vector,
        // provided by `parts[0..2]`; `request` and `protocol` outlive the
        // call, which copies the bytes into the connection's output buffer.
        unsafe {
            xcb_send_request(
                connection.get_raw_conn(),
                flags,
                parts.as_mut_ptr().add(2),
                &protocol,
            )
        }
    }
}
