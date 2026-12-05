// SPDX-License-Identifier: AGPL-3.0-only
//! `BPANE-GPU-LEASE` requests over a shared XCB connection.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::os::fd::{FromRawFd, OwnedFd};

use xcb::x;

use crate::ffi::xcb_raw as raw;
use crate::lease_wire::{LEASE_NAME, LEASE_VERSION, LeaseReply, OP_ACQUIRE, OP_RELEASE, STATUS_OK};

use super::LeaseFrame;

/// Process-global extension record; libxcb fills `global_id` under its own lock.
struct ExtensionRecord(UnsafeCell<raw::XcbExtension>);

// SAFETY: the record is only ever handed to libxcb, which serializes its one
// write (`global_id`) with an internal global mutex; Rust never reads it.
unsafe impl Sync for ExtensionRecord {}

static EXTENSION: ExtensionRecord = ExtensionRecord(UnsafeCell::new(raw::XcbExtension {
    name: LEASE_NAME.as_ptr(),
    global_id: 0,
}));

/// An XCB connection on which the lease extension is present.
pub struct LeaseConnection {
    connection: xcb::Connection,
}

/// Raw outcome of one request: a decoded reply with its descriptors, or an X error code.
struct RoundTrip {
    reply: Option<(LeaseReply, Vec<OwnedFd>)>,
    error: Option<u8>,
}

impl LeaseConnection {
    /// Connects to `$DISPLAY` and requires the lease extension.
    ///
    /// # Panics
    ///
    /// Panics (aborting the probe) if the connection or extension is missing.
    pub fn connect() -> Self {
        let connection = xcb::Connection::connect(None);
        assert!(
            connection.is_ok(),
            "connection && !xcb_connection_has_error(connection)"
        );
        Self::adopt(connection.expect("checked above").0)
    }

    /// Wraps an existing connection and requires the lease extension.
    ///
    /// # Panics
    ///
    /// Panics if the connection is broken or the extension is absent.
    pub fn adopt(connection: xcb::Connection) -> Self {
        assert!(
            connection.has_error().is_ok(),
            "connection && !xcb_connection_has_error(connection)"
        );
        // SAFETY: the connection is live and `EXTENSION` is a static record
        // with a NUL-terminated name; libxcb returns null or a reply it owns
        // for the lifetime of the connection.
        let present = unsafe {
            let info = raw::xcb_get_extension_data(connection.get_raw_conn(), EXTENSION.0.get());
            !info.is_null() && (*info).present != 0
        };
        assert!(present, "info && info->present");
        Self { connection }
    }

    pub fn xcb(&self) -> &xcb::Connection {
        &self.connection
    }

    /// The first screen of the display.
    pub fn screen(&self) -> Option<&x::Screen> {
        self.connection.get_setup().roots().next()
    }

    fn round_trip(&self, minor: u8, token: Option<&LeaseReply>, bytes: usize) -> RoundTrip {
        assert!(bytes <= 20 && bytes % 4 == 0);
        // Header word is filled by libxcb (major opcode, minor, length).
        let mut request = [0u32; 5];
        if let Some(token) = token {
            request[1] = token.slot;
            request[2] = token.lease;
            request[3] = token.generation;
        }
        let empty = libc::iovec {
            iov_base: std::ptr::null_mut(),
            iov_len: 0,
        };
        let mut parts = [empty; 4];
        parts[2] = libc::iovec {
            iov_base: request.as_mut_ptr().cast(),
            iov_len: bytes,
        };
        let protocol = raw::XcbProtocolRequest {
            count: 2,
            ext: EXTENSION.0.get(),
            opcode: minor,
            isvoid: 0,
        };
        let connection = self.connection.get_raw_conn();
        let mut failure = std::ptr::null_mut();
        // SAFETY: libxcb requires two scratch iovecs before the passed vector,
        // provided by `parts[0..2]`; `request` outlives the call and covers
        // `bytes` (at most 20) bytes. Reply and error are malloc'd by libxcb,
        // decoded by `take_reply` and freed exactly once here.
        unsafe {
            let sequence = raw::xcb_send_request(
                connection,
                raw::XCB_REQUEST_CHECKED | raw::XCB_REQUEST_REPLY_FDS,
                parts.as_mut_ptr().add(2),
                &protocol,
            );
            let reply = raw::xcb_wait_for_reply(connection, sequence, &mut failure);
            let error = (!failure.is_null()).then(|| (*failure).error_code);
            libc::free(failure.cast());
            let decoded = (!reply.is_null()).then(|| self.take_reply(reply));
            libc::free(reply);
            RoundTrip {
                reply: decoded.flatten(),
                error,
            }
        }
    }

    /// # Safety
    ///
    /// `reply` must be a non-null reply buffer returned by `xcb_wait_for_reply`
    /// for a request sent with `XCB_REQUEST_REPLY_FDS` on this connection.
    unsafe fn take_reply(&self, reply: *mut c_void) -> Option<(LeaseReply, Vec<OwnedFd>)> {
        // SAFETY: every X reply has a 32-byte header; the full 128 bytes are
        // read only once the length word proves 24 extra units follow.
        let wire = unsafe {
            if reply.cast::<u32>().add(1).read() != 24 {
                return None;
            }
            LeaseReply::from_bytes(&reply.cast::<[u8; 128]>().read())
        };
        let mut descriptors = Vec::new();
        if wire.nfd >= 1 && wire.nfd <= 5 {
            // SAFETY: libxcb stores exactly `nfd` received descriptors after
            // the reply; ownership of each passes to the caller.
            unsafe {
                let fds = raw::xcb_get_reply_fds(self.connection.get_raw_conn(), reply, 128);
                for index in 0..usize::from(wire.nfd) {
                    let fd = fds.add(index).read();
                    assert!(fd >= 0);
                    descriptors.push(OwnedFd::from_raw_fd(fd));
                }
            }
        }
        Some((wire, descriptors))
    }

    /// Sends a request that must succeed and returns its validated reply.
    ///
    /// # Panics
    ///
    /// Panics on an X error or a reply with the wrong length or version.
    pub fn request(&self, minor: u8, token: Option<&LeaseReply>, bytes: usize) -> LeaseReply {
        self.request_with_fds(minor, token, bytes).0
    }

    fn request_with_fds(
        &self,
        minor: u8,
        token: Option<&LeaseReply>,
        bytes: usize,
    ) -> (LeaseReply, Vec<OwnedFd>) {
        let outcome = self.round_trip(minor, token, bytes);
        if let Some(code) = outcome.error {
            eprintln!("lease X error={code} minor={minor}");
        }
        assert!(outcome.error.is_none(), "!failure");
        let (reply, descriptors) = outcome.reply.expect("reply && reply->length == 24");
        assert!(reply.length == 24 && reply.version == LEASE_VERSION);
        assert!(reply.nfd <= 5);
        (reply, descriptors)
    }

    /// Sends a malformed or unauthorized request that must fail with `error`.
    ///
    /// # Panics
    ///
    /// Panics if the server answers differently.
    pub fn expect_error(&self, minor: u8, token: Option<&LeaseReply>, bytes: usize, error: u8) {
        let outcome = self.round_trip(minor, token, bytes);
        assert!(outcome.error == Some(error) && outcome.reply.is_none());
    }

    /// Acquires a frame and requires the given status.
    ///
    /// # Panics
    ///
    /// Panics if the status differs or the descriptor count is inconsistent.
    pub fn acquire(&self, status: u32) -> LeaseFrame {
        let (reply, descriptors) = self.request_with_fds(OP_ACQUIRE, None, 16);
        assert!(reply.status == status);
        if status == STATUS_OK {
            assert!(
                reply.planes >= 1 && reply.planes <= 4 && u32::from(reply.nfd) == reply.planes + 1
            );
            assert!(descriptors.len() == usize::from(reply.nfd));
        } else {
            assert!(reply.nfd == 0);
        }
        LeaseFrame::new(reply, descriptors)
    }

    /// Releases a frame. The caller has completed all GPU reads, including any
    /// asynchronous analysis.
    pub fn release(&self, frame: &mut LeaseFrame) {
        self.request(OP_RELEASE, Some(&frame.wire), 16);
        frame.close_descriptors();
    }
}
