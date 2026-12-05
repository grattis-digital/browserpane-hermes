// SPDX-License-Identifier: AGPL-3.0-only
//! Event queueing against a scripted X server on a socket pair.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use xcb::x;

use super::{poll_event_code, queued_event_code};

/// An event code no core request or reply uses.
const EVENT: u8 = 91;

/// The smallest accepted connection setup: no vendor, formats or screens.
fn setup() -> [u8; 40] {
    let mut setup = [0u8; 40];
    setup[0] = 1; // success
    setup[2..4].copy_from_slice(&11u16.to_ne_bytes());
    setup[6..8].copy_from_slice(&8u16.to_ne_bytes()); // 32 more bytes
    setup[12..16].copy_from_slice(&0x0020_0000u32.to_ne_bytes()); // id base
    setup[16..20].copy_from_slice(&0x001f_ffffu32.to_ne_bytes()); // id mask
    setup[26..28].copy_from_slice(&u16::MAX.to_ne_bytes()); // request length
    setup
}

/// Answers the handshake, then one `GetInputFocus` with an event followed by
/// the reply in a single write, and returns the socket to keep it open.
fn serve(mut server: UnixStream) -> UnixStream {
    let mut hello = [0u8; 12];
    server.read_exact(&mut hello).expect("setup request");
    server.write_all(&setup()).expect("setup");
    let mut request = [0u8; 4];
    server.read_exact(&mut request).expect("request");
    assert_eq!(request[0], 43, "GetInputFocus");
    let mut answer = [0u8; 64];
    answer[0] = EVENT;
    answer[2..4].copy_from_slice(&1u16.to_ne_bytes());
    answer[32] = 1; // reply
    answer[34..36].copy_from_slice(&1u16.to_ne_bytes());
    server.write_all(&answer).expect("event and reply");
    server
}

fn readable(fd: i32) -> bool {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `poll` is one live, writable pollfd.
    unsafe { libc::poll(&raw mut poll, 1, 0) > 0 }
}

/// The stall behind the live loop's pre-sleep drain: a round trip moves an
/// event that arrived with the reply into libxcb's queue, after which the
/// socket is not readable although an event is pending.
#[test]
fn a_round_trip_queues_events_the_socket_no_longer_shows() {
    let (client, server) = UnixStream::pair().expect("socketpair");
    let server = std::thread::spawn(move || serve(server));
    let connection = xcb::Connection::connect_with_fd(client.into(), None).expect("connect");
    let fd = connection.as_raw_fd();
    let cookie = connection.send_request(&x::GetInputFocus {});
    connection.wait_for_reply(cookie).expect("reply");
    assert!(!readable(fd));
    assert_eq!(queued_event_code(&connection), Some(EVENT));
    assert_eq!(queued_event_code(&connection), None);
    assert_eq!(poll_event_code(&connection), None);
    drop(server.join().expect("server"));
}
