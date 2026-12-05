// SPDX-License-Identifier: AGPL-3.0-only
//! The four X DAMAGE requests the live consumer needs, over a shared XCB connection.
//!
//! They are encoded here instead of through the `xcb` crate's `damage`
//! feature, which would also link the XFIXES, RENDER and SHAPE client
//! libraries the runtime image does not install.

use xcb::Xid;
use xcb::x;

use crate::ffi::xcb_raw as raw;

static EXTENSION: raw::ExtensionRecord = raw::ExtensionRecord::new(c"DAMAGE");

const QUERY_VERSION: u8 = 0;
const CREATE: u8 = 1;
const DESTROY: u8 = 2;
const SUBTRACT: u8 = 3;
/// `XCB_DAMAGE_NOTIFY`, relative to the extension's first event.
const NOTIFY: u8 = 0;
/// `XCB_DAMAGE_REPORT_LEVEL_NON_EMPTY`.
const REPORT_LEVEL_NON_EMPTY: u8 = 3;

/// Request bytes: four header bytes for libxcb, then native-endian words.
fn request<const N: usize>(words: [u32; N]) -> Vec<u8> {
    let mut bytes = vec![0u8; 4];
    bytes.extend(words.iter().flat_map(|word| word.to_ne_bytes()));
    bytes
}

/// A non-empty-level damage object on one drawable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageWatch {
    damage: u32,
    event_code: u8,
}

/// Why [`DamageWatch::create`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageError {
    /// The server does not have the DAMAGE extension.
    Missing,
    /// Version negotiation got no reply.
    Version,
    /// The create request raised an X error.
    Create,
}

impl DamageWatch {
    /// Negotiates version 1.1 and creates the damage object (checked).
    pub fn create(connection: &xcb::Connection, drawable: x::Window) -> Result<Self, DamageError> {
        let first_event = EXTENSION.query(connection).ok_or(DamageError::Missing)?;
        let sequence = EXTENSION.send(
            connection,
            QUERY_VERSION,
            raw::XCB_REQUEST_CHECKED,
            true,
            &mut request([1, 1]),
        );
        // SAFETY: the connection is live; a null error pointer asks libxcb to
        // queue errors as events. The reply is malloc'd and freed here unread.
        let answered = unsafe {
            let reply =
                raw::xcb_wait_for_reply(connection.get_raw_conn(), sequence, std::ptr::null_mut());
            libc::free(reply);
            !reply.is_null()
        };
        if !answered {
            return Err(DamageError::Version);
        }
        let damage: x::Pixmap = connection.generate_id();
        let damage = damage.resource_id();
        let mut body = request([damage, drawable.resource_id(), 0]);
        body[12] = REPORT_LEVEL_NON_EMPTY;
        let sequence = EXTENSION.send(
            connection,
            CREATE,
            raw::XCB_REQUEST_CHECKED,
            false,
            &mut body,
        );
        // SAFETY: the connection is live and `sequence` is a checked void
        // request; libxcb returns null or a malloc'd error freed here.
        let failed = unsafe {
            let error = raw::xcb_request_check(connection.get_raw_conn(), sequence);
            libc::free(error.cast());
            !error.is_null()
        };
        if failed {
            return Err(DamageError::Create);
        }
        Ok(Self {
            damage,
            event_code: first_event + NOTIFY,
        })
    }

    /// Event code (`response_type & 127`) of this display's `DamageNotify`.
    pub fn event_code(&self) -> u8 {
        self.event_code
    }

    /// Queues `Subtract(damage, None, None)`: acknowledge everything reported.
    pub fn subtract_all(&self, connection: &xcb::Connection) {
        EXTENSION.send(
            connection,
            SUBTRACT,
            0,
            false,
            &mut request([self.damage, 0, 0]),
        );
    }

    /// Queues the destroy request.
    pub fn destroy(self, connection: &xcb::Connection) {
        EXTENSION.send(connection, DESTROY, 0, false, &mut request([self.damage]));
    }
}

/// Frees a libxcb event and returns its `response_type & 127`, if any.
///
/// # Safety
///
/// `event` must be null or an event just returned by libxcb, which is a
/// malloc'd block of at least 32 bytes that the caller owns.
unsafe fn take_code(event: *mut std::ffi::c_void) -> Option<u8> {
    if event.is_null() {
        return None;
    }
    // SAFETY: per the contract the first byte is the response type and the
    // block is freed exactly once, here.
    unsafe {
        let code = event.cast::<u8>().read() & 127;
        libc::free(event);
        Some(code)
    }
}

/// Takes one queued event or error and returns `response_type & 127`.
///
/// X errors arrive with code zero. Like `xcb_poll_for_event`, this reads
/// from the socket without blocking and returns `None` when nothing is queued.
pub fn poll_event_code(connection: &xcb::Connection) -> Option<u8> {
    // SAFETY: the connection is live and the result is null or a new event.
    unsafe { take_code(raw::xcb_poll_for_event(connection.get_raw_conn())) }
}

/// Like [`poll_event_code`], but only takes an event libxcb has already read.
///
/// Waiting for a reply reads whatever else the server sent and queues those
/// events inside libxcb, on any thread sharing the connection. The socket is
/// then no longer readable, so call this before sleeping in `poll` on it.
/// Like `xcb_poll_for_queued_event`, this never touches the socket.
pub fn queued_event_code(connection: &xcb::Connection) -> Option<u8> {
    // SAFETY: the connection is live and the result is null or a new event.
    unsafe { take_code(raw::xcb_poll_for_queued_event(connection.get_raw_conn())) }
}

#[cfg(test)]
#[path = "xcb_damage_tests.rs"]
mod tests;
