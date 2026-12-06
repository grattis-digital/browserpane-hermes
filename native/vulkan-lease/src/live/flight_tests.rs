// SPDX-License-Identifier: AGPL-3.0-only

use super::{BATCH_FRAMING, BYTE_BUDGET, Flight, MESSAGE_BUDGET, Sent, Verdict, WINDOW_MAX};

/// A small packet: a few changed tiles.
fn sent(serial: u32) -> Sent {
    Sent {
        serial,
        sent_at: f64::from(serial) * 10.0,
        messages: 3 + BATCH_FRAMING,
        bytes: 4096,
    }
}

/// The largest packet of a `width` x `height` frame, in messages.
fn full(width: u32, height: u32) -> u32 {
    width.div_ceil(64) * height.div_ceil(64) + BATCH_FRAMING
}

const SMALL: (u32, u32) = (3 + BATCH_FRAMING, 4096);

fn room(flight: &Flight) -> bool {
    flight.room(SMALL.0, SMALL.1)
}

#[test]
fn only_the_two_supported_windows_parse() {
    assert_eq!(Flight::parse_window("1"), Some(1));
    assert_eq!(Flight::parse_window("2"), Some(2));
    for value in [
        "", "0", "3", "02", "2.0", " 2", "2 ", "+2", "two", "1,2", "-1",
    ] {
        assert_eq!(Flight::parse_window(value), None, "{value:?}");
    }
    assert_eq!(WINDOW_MAX, 2);
}

#[test]
fn a_window_of_one_is_stop_and_wait() {
    let mut flight = Flight::new(1);
    assert!(flight.is_empty() && room(&flight));
    flight.push(sent(7));
    assert!(!flight.is_empty() && !room(&flight));
    assert_eq!(flight.oldest_sent_at(), Some(70.0));
    // Neither an older nor a newer serial is the packet in flight.
    for serial in [0, 6, 8, u32::MAX] {
        assert_eq!(flight.acknowledge(serial, false), Verdict::Stale);
        assert_eq!(flight.acknowledge(serial, true), Verdict::Stale);
    }
    assert!(!room(&flight));
    assert_eq!(flight.acknowledge(7, false), Verdict::Applied(sent(7)));
    assert!(flight.is_empty() && room(&flight));
    assert_eq!(flight.oldest_sent_at(), None);
    // A repeated acknowledgement finds nothing in flight.
    assert_eq!(flight.acknowledge(7, false), Verdict::Stale);
}

#[test]
fn two_packets_fly_and_are_confirmed_in_order() {
    let mut flight = Flight::new(2);
    flight.push(sent(1));
    assert!(
        room(&flight),
        "the second packet does not wait for the first"
    );
    flight.push(sent(2));
    assert!(!room(&flight), "the window bounds what is unacknowledged");
    assert_eq!(flight.oldest_sent_at(), Some(10.0));
    assert_eq!(flight.acknowledge(1, false), Verdict::Applied(sent(1)));
    assert_eq!(flight.oldest_sent_at(), Some(20.0));
    assert!(room(&flight));
    flight.push(sent(3));
    assert!(!room(&flight));
    assert_eq!(flight.acknowledge(2, false), Verdict::Applied(sent(2)));
    assert_eq!(flight.acknowledge(3, false), Verdict::Applied(sent(3)));
    assert!(flight.is_empty());
}

#[test]
fn a_rejection_of_either_packet_is_reported_and_leaves_the_reset_to_the_caller() {
    for rejected in [1, 2] {
        let mut flight = Flight::new(2);
        flight.push(sent(1));
        flight.push(sent(2));
        assert_eq!(flight.acknowledge(rejected, true), Verdict::Rejected);
        assert!(!flight.is_empty(), "only the caller's reset empties it");
        flight.clear();
        // Whatever the receiver still says about the dropped chain is stale.
        for serial in [1, 2] {
            assert_eq!(flight.acknowledge(serial, false), Verdict::Stale);
            assert_eq!(flight.acknowledge(serial, true), Verdict::Stale);
        }
        assert!(flight.is_empty() && room(&flight));
    }
}

#[test]
fn a_reset_between_two_packets_makes_both_acknowledgements_stale() {
    let mut flight = Flight::new(2);
    flight.push(sent(4));
    flight.push(sent(5));
    flight.clear();
    assert_eq!(flight.oldest_sent_at(), None);
    assert_eq!(flight.acknowledge(4, false), Verdict::Stale);
    // The refresh after the reset is the only packet in flight.
    flight.push(sent(6));
    assert_eq!(flight.acknowledge(5, false), Verdict::Stale);
    assert_eq!(flight.acknowledge(5, true), Verdict::Stale);
    assert_eq!(flight.oldest_sent_at(), Some(60.0));
    assert_eq!(flight.acknowledge(6, false), Verdict::Applied(sent(6)));
}

#[test]
fn a_stale_acknowledgement_changes_nothing() {
    let mut flight = Flight::new(2);
    flight.push(sent(10));
    flight.push(sent(12));
    let before = flight;
    for serial in [0, 1, 9, 11, 13, u32::MAX] {
        assert_eq!(flight.acknowledge(serial, false), Verdict::Stale);
        assert_eq!(flight.acknowledge(serial, true), Verdict::Stale);
    }
    assert_eq!(flight, before);
}

#[test]
fn confirming_the_newer_packet_first_is_a_gap_and_demotion_is_stop_and_wait() {
    let mut flight = Flight::new(2);
    flight.push(sent(1));
    flight.push(sent(2));
    let before = flight;
    assert_eq!(flight.acknowledge(2, false), Verdict::Gap);
    assert_eq!(flight, before, "a gap is the caller's to reset");
    flight.demote();
    flight.clear();
    assert_eq!(flight.window(), 1);
    flight.push(sent(3));
    assert!(!room(&flight));
    assert_eq!(flight.acknowledge(3, false), Verdict::Applied(sent(3)));
    assert!(room(&flight));
}

#[test]
fn a_disconnect_with_two_packets_in_flight_leaves_nothing_behind() {
    let mut flight = Flight::new(2);
    flight.push(sent(1));
    flight.push(sent(2));
    flight.clear();
    assert!(flight.is_empty());
    assert_eq!(flight.oldest_sent_at(), None);
    assert_eq!(flight.window(), 2, "a disconnect is not a demotion");
    for serial in [1, 2] {
        assert_eq!(flight.acknowledge(serial, false), Verdict::Stale);
    }
    // The next session's packets fly as the first ones did.
    flight.push(sent(3));
    assert!(room(&flight));
}

#[test]
fn a_second_packet_needs_both_to_fit_the_queue_behind_the_sender() {
    let packet = |messages, bytes| Sent {
        serial: 1,
        sent_at: 0.0,
        messages,
        bytes,
    };
    // Two full 1280x720 batches fit; that is the case the window is for.
    let mut flight = Flight::new(2);
    flight.push(packet(full(1280, 720), 1 << 20));
    assert!(flight.room(full(1280, 720), 9 << 20));
    assert!(2 * full(1280, 720) <= MESSAGE_BUDGET);
    // A full 1920x1080 batch never shares the queue, however small the other.
    assert!(!flight.room(full(1920, 1080), 9 << 20));
    let mut flight = Flight::new(2);
    flight.push(packet(BATCH_FRAMING, 10));
    assert!(!flight.room(full(1920, 1080), 9 << 20));
    // In between it depends on what is in flight.
    let mut flight = Flight::new(2);
    flight.push(packet(MESSAGE_BUDGET - full(1365, 767), 10));
    assert!(flight.room(full(1365, 767), 9 << 20));
    let mut flight = Flight::new(2);
    flight.push(packet(MESSAGE_BUDGET - full(1365, 767) + 1, 10));
    assert!(!flight.room(full(1365, 767), 9 << 20));
    // Bytes are bounded the same way.
    let mut flight = Flight::new(2);
    flight.push(packet(BATCH_FRAMING, 7 << 20));
    assert!(flight.room(BATCH_FRAMING, 9 << 20));
    assert_eq!(BYTE_BUDGET, 16 << 20);
    let mut flight = Flight::new(2);
    flight.push(packet(BATCH_FRAMING, (7 << 20) + 1));
    assert!(!flight.room(BATCH_FRAMING, 9 << 20));
    // An empty flight always has room: one batch at a time is the baseline.
    assert!(Flight::new(1).room(u32::MAX, u32::MAX));
    assert!(Flight::new(2).room(u32::MAX, u32::MAX));
}
