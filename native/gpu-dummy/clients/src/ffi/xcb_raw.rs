// SPDX-License-Identifier: AGPL-3.0-only
//! libxcb's public extension-request API (`xcbext.h`).
//!
//! The `xcb` crate keeps these entry points private, and the lease extension
//! is not part of any generated protocol binding.

use std::ffi::{c_char, c_int, c_uint, c_void};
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
}
