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
fn only_the_supported_windows_parse() {
    assert_eq!(Flight::parse_window("1"), Some(1));
    assert_eq!(Flight::parse_window("2"), Some(2));
    assert_eq!(Flight::parse_window("3"), Some(3));
    assert_eq!(Flight::parse_window("4"), Some(4));
    for value in [
        "", "0", "5", "8", "02", "04", "2.0", " 2", "4 ", "+2", "two", "1,2", "-1", "auto",
    ] {
        assert_eq!(Flight::parse_window(value), None, "{value:?}");
    }
    assert_eq!(WINDOW_MAX, 4);
}

#[test]
fn four_packets_fly_and_are_confirmed_in_order() {
    for window in [3, 4] {
        let mut flight = Flight::new(window);
        for serial in 1..=window as u32 {
            assert!(room(&flight), "{window}");
            flight.push(sent(serial));
        }
        assert!(!room(&flight), "{window}");
        assert_eq!(flight.oldest_sent_at(), Some(10.0));
        for serial in 1..=window as u32 {
            assert_eq!(
                flight.acknowledge(serial, false),
                Verdict::Applied(sent(serial))
            );
            // Each confirmation makes room for exactly one more.
            assert!(room(&flight));
        }
        assert!(flight.is_empty());
    }
}

#[test]
fn at_any_depth_a_rejection_is_reported_and_a_newer_confirmation_is_a_gap() {
    for at in 1..=4 {
        let mut flight = Flight::new(4);
        (1..=4).for_each(|serial| flight.push(sent(serial)));
        assert_eq!(flight.acknowledge(at, true), Verdict::Rejected);
        let mut flight = Flight::new(4);
        (1..=4).for_each(|serial| flight.push(sent(serial)));
        let expected = if at == 1 {
            Verdict::Applied(sent(1))
        } else {
            Verdict::Gap
        };
        assert_eq!(flight.acknowledge(at, false), expected);
        // The caller resets for a gap; until then nothing has moved.
        if at > 1 {
            assert_eq!(flight.oldest_sent_at(), Some(10.0));
            flight.demote();
            flight.clear();
            assert_eq!(flight.window(), 1);
            assert!(room(&flight));
            flight.push(sent(5));
            assert!(!room(&flight));
        }
    }
}

#[test]
fn a_deeper_window_holds_no_more_than_two_of_the_largest_batches() {
    let packet = |serial, messages| Sent {
        serial,
        sent_at: 0.0,
        messages,
        bytes: 1 << 20,
    };
    // 1920x1080: a second full batch fits beside a full one, a third does
    // not, whatever the window. Small ones beside it do, up to the window.
    let largest = full(1920, 1080);
    assert_eq!(MESSAGE_BUDGET, 2 * largest);
    let mut flight = Flight::new(4);
    flight.push(packet(1, largest));
    assert!(flight.room(largest, 9 << 20));
    flight.push(packet(2, largest));
    assert!(!flight.room(largest, 9 << 20));
    let mut flight = Flight::new(4);
    flight.push(packet(1, largest));
    flight.push(packet(2, SMALL.0));
    assert!(!flight.room(largest, 9 << 20));
    let mut flight = Flight::new(4);
    for serial in 1..=3 {
        flight.push(packet(serial, SMALL.0));
        assert!(flight.room(largest, 9 << 20));
    }
    flight.push(packet(4, SMALL.0));
    assert!(!flight.room(SMALL.0, SMALL.1));
    // 1280x720: four full batches fit; at 1365x767 three do.
    for ((width, height), fits) in [((1280, 720), 4), ((1365, 767), 3)] {
        let mut flight = Flight::new(4);
        let mut flying = 0;
        while flight.room(full(width, height), 9 << 20) && flying < 4 {
            flying += 1;
            flight.push(packet(flying, full(width, height)));
        }
        assert_eq!(flying, fits, "{width}x{height}");
    }
    // Bytes: three packets in flight leave room for the largest only while
    // they hold 7 MiB together, as one did with a window of two.
    let mut flight = Flight::new(4);
    for serial in 1..=3 {
        flight.push(Sent {
            serial,
            sent_at: 0.0,
            messages: BATCH_FRAMING,
            bytes: (7 << 20) / 3,
        });
    }
    assert!(flight.room(BATCH_FRAMING, 9 << 20));
    let mut flight = Flight::new(4);
    flight.push(packet(1, BATCH_FRAMING));
    flight.push(packet(2, BATCH_FRAMING));
    flight.push(Sent {
        serial: 3,
        sent_at: 0.0,
        messages: BATCH_FRAMING,
        bytes: (5 << 20) + 1,
    });
    assert!(!flight.room(BATCH_FRAMING, 9 << 20));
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
    // Two full batches fit at every size, the largest included.
    for (width, height) in [(1280, 720), (1365, 767), (1920, 1080)] {
        let mut flight = Flight::new(2);
        flight.push(packet(full(width, height), 1 << 20));
        assert!(flight.room(full(width, height), 9 << 20));
    }
    assert_eq!(full(1920, 1080), 515);
    assert!(2 * full(1920, 1080) <= MESSAGE_BUDGET);
    // The bound itself: what is in flight and the largest next batch together.
    let mut flight = Flight::new(2);
    flight.push(packet(MESSAGE_BUDGET - full(1920, 1080), 10));
    assert!(flight.room(full(1920, 1080), 9 << 20));
    let mut flight = Flight::new(2);
    flight.push(packet(MESSAGE_BUDGET - full(1920, 1080) + 1, 10));
    assert!(!flight.room(full(1920, 1080), 9 << 20));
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
