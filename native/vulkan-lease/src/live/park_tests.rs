// SPDX-License-Identifier: AGPL-3.0-only

use super::{ACK_TIMEOUT_MS, Event, Outage, RETRY_FIRST_MS, RETRY_MAX_MS};
use crate::live::flight::{Flight, Sent, Verdict};

/// Parks `outage` for a packet written at `sent_at`; returns the delay.
fn time_out(outage: &mut Outage, sent_at: f64) -> (f64, f64) {
    let now = sent_at + ACK_TIMEOUT_MS + 1.0;
    assert_eq!(outage.check(Some(sent_at), now - 2.0), None);
    let Some(Event::Parked { delay_ms, .. }) = outage.check(Some(sent_at), now) else {
        panic!("no timeout");
    };
    assert!(outage.parked() && !outage.may_send(true));
    (now, delay_ms)
}

#[test]
fn a_timeout_parks_and_a_late_acknowledgement_resumes_at_once() {
    let mut outage = Outage::default();
    assert!(outage.may_send(true) && outage.may_send(false) && !outage.resume());
    let (now, delay) = time_out(&mut outage, 0.0);
    assert_eq!(delay, RETRY_FIRST_MS);
    // Long before the delay is over.
    assert_eq!(outage.check(None, now + 10.0), None);
    assert!(outage.resume());
    assert!(!outage.parked() && outage.may_send(true));
    // Resuming once is enough; the delay no longer applies.
    assert!(!outage.resume());
    assert_eq!(outage.check(None, now + delay), None);
}

#[test]
fn a_parked_sender_retries_after_its_delay_and_not_before() {
    let mut outage = Outage::default();
    let (now, delay) = time_out(&mut outage, 100.0);
    assert_eq!(outage.check(None, now + delay - 1.0), None);
    assert!(outage.parked());
    assert_eq!(
        outage.check(None, now + delay),
        Some(Event::Retry { retries: 1 })
    );
    assert!(!outage.parked() && outage.may_send(true));
    // Once.
    assert_eq!(outage.check(None, now + delay + 1.0), None);
    assert_eq!((outage.total_timeouts, outage.total_retries), (1, 1));
}

#[test]
fn the_delay_doubles_with_every_timeout_up_to_its_cap() {
    let mut outage = Outage::default();
    let mut sent_at = 0.0;
    let mut delays = Vec::new();
    for _ in 0..7 {
        let (now, delay) = time_out(&mut outage, sent_at);
        delays.push(delay);
        assert!(matches!(
            outage.check(None, now + delay),
            Some(Event::Retry { .. })
        ));
        // The retry is a refresh written at once, under the same timeout.
        sent_at = now + delay;
    }
    assert_eq!(
        delays,
        [
            2000.0, 4000.0, 8000.0, 16_000.0, 30_000.0, 30_000.0, 30_000.0
        ]
    );
    assert_eq!(RETRY_MAX_MS, 30_000.0);
    assert_eq!((outage.total_timeouts, outage.total_retries), (7, 7));
}

#[test]
fn an_acknowledgement_ends_the_outage_and_the_next_starts_over() {
    let mut outage = Outage::default();
    assert_eq!(outage.confirmed(0.0), None);
    let (now, delay) = time_out(&mut outage, 0.0);
    outage.check(None, now + delay);
    let (now, delay) = time_out(&mut outage, now + delay);
    assert_eq!(delay, 4000.0);
    assert!(outage.resume());
    assert_eq!(
        outage.confirmed(now + 500.0),
        Some((now + 500.0 - (ACK_TIMEOUT_MS + 1.0), 2))
    );
    assert!(outage.may_send(false) && outage.confirmed(now + 600.0).is_none());
    let (_, delay) = time_out(&mut outage, now + 1000.0);
    assert_eq!(delay, RETRY_FIRST_MS);
}

#[test]
fn a_refresh_request_while_parked_resumes_at_once_and_keeps_the_schedule() {
    let mut outage = Outage::default();
    let (now, _) = time_out(&mut outage, 0.0);
    // A join, a reset or a cache miss during the delay.
    assert!(outage.resume());
    assert!(outage.may_send(true));
    // That refresh is not acknowledged either: the schedule goes on.
    let (_, delay) = time_out(&mut outage, now + 1.0);
    assert_eq!(delay, 4000.0);
}

#[test]
fn after_resuming_one_refresh_at_a_time_under_the_same_timeout() {
    let mut outage = Outage::default();
    let (now, delay) = time_out(&mut outage, 0.0);
    outage.check(None, now + delay);
    assert!(outage.may_send(true) && !outage.may_send(false));
    let sent_at = now + delay;
    assert_eq!(outage.check(Some(sent_at), sent_at + ACK_TIMEOUT_MS), None);
    assert!(matches!(
        outage.check(Some(sent_at), sent_at + ACK_TIMEOUT_MS + 1.0),
        Some(Event::Parked { timeouts: 2, .. })
    ));
}

/// The sender as `Live` drives it, window one and a screen that always
/// changes, with leases counted instead of held: a capture holds its frame
/// until its acknowledgement makes it the reference, which returns the one
/// before, and a reset returns both.
struct Model {
    outage: Outage,
    flight: Flight,
    serial: u32,
    current: bool,
    reference: bool,
    sent: Vec<f64>,
    delays: Vec<f64>,
}

impl Model {
    fn new() -> Self {
        Self {
            outage: Outage::default(),
            flight: Flight::new(1),
            serial: 0,
            current: false,
            reference: false,
            sent: Vec::new(),
            delays: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.flight.clear();
        self.current = false;
        self.reference = false;
    }

    fn turn(&mut self, now: f64) {
        match self.outage.check(self.flight.oldest_sent_at(), now) {
            Some(Event::Parked { delay_ms, .. }) => {
                self.reset();
                self.delays.push(delay_ms);
            }
            Some(Event::Retry { .. }) | None => {}
        }
        if self.outage.parked() {
            assert!(!self.current && !self.reference, "a lease while parked");
        }
        if self.outage.may_send(self.flight.is_empty()) && self.flight.room(10, 1000) {
            self.serial += 1;
            self.current = true;
            self.flight.push(Sent {
                serial: self.serial,
                sent_at: now,
                messages: 10,
                bytes: 1000,
            });
            self.sent.push(now);
        }
    }

    /// As `Live::picture`: paused, everything is dropped.
    fn picture(&mut self, wanted: bool) {
        if !wanted && self.outage.pause() {
            self.reset();
        } else if wanted {
            self.outage.unpause();
        }
    }

    fn acknowledge(&mut self, serial: u32, now: f64) {
        match self.flight.acknowledge(serial, false) {
            Verdict::Applied(_) => {
                self.reference = std::mem::take(&mut self.current);
                self.outage.confirmed(now);
            }
            Verdict::Stale => {
                self.outage.resume();
            }
            Verdict::Rejected | Verdict::Gap => self.reset(),
        }
    }
}

#[test]
fn a_silent_receiver_gets_a_refresh_per_delay_and_no_lease_while_parked() {
    let mut model = Model::new();
    for step in 0..12_000 {
        model.turn(f64::from(step) * 10.0);
    }
    // Each refresh waits out the timeout, then the delay.
    assert_eq!(
        model.sent,
        [0.0, 7010.0, 16_020.0, 29_030.0, 50_040.0, 85_050.0]
    );
    assert_eq!(
        model.delays,
        [2000.0, 4000.0, 8000.0, 16_000.0, 30_000.0, 30_000.0]
    );
    assert!(model.outage.parked());
}

#[test]
fn a_late_acknowledgement_brings_the_reference_back_with_a_refresh() {
    let mut model = Model::new();
    for step in 0..=600 {
        model.turn(f64::from(step) * 10.0);
    }
    assert!(model.outage.parked() && model.sent == [0.0]);
    // Packet 1 is acknowledged after the timeout: too late to be the
    // reference, but the receiver is there. The next turn sends a refresh.
    model.acknowledge(1, 6000.0);
    model.turn(6000.0);
    assert_eq!(model.sent, [0.0, 6000.0]);
    assert!(model.current && !model.reference);
    // An acknowledgement of something older is still not the refresh's.
    model.acknowledge(1, 6050.0);
    assert!(model.current && !model.reference && !model.flight.is_empty());
    model.acknowledge(2, 6100.0);
    assert!(model.reference && !model.current);
    assert_eq!(model.outage.confirmed(6200.0), None);
    model.turn(6200.0);
    assert_eq!(model.sent, [0.0, 6000.0, 6200.0]);
}

#[test]
fn a_paused_sender_captures_nothing_times_nothing_out_and_never_retries() {
    let mut model = Model::new();
    model.turn(0.0);
    assert_eq!(model.sent, [0.0]);
    // The viewer hides before packet 1 is acknowledged.
    model.picture(false);
    assert!(model.flight.is_empty() && !model.current && !model.reference);
    // An hour without an answer: no timeout, no retry, no capture.
    for step in 1..360_000 {
        model.turn(f64::from(step) * 10.0);
        assert!(!model.current && !model.reference, "a lease while paused");
    }
    assert_eq!(model.sent, [0.0]);
    assert!(model.delays.is_empty());
    assert!(model.outage.paused() && !model.outage.parked());
    assert_eq!(
        (model.outage.total_timeouts, model.outage.total_retries),
        (0, 0)
    );
    // A late acknowledgement or a refresh request does not end the pause.
    model.acknowledge(1, 3_600_000.0);
    assert!(model.outage.paused() && !model.outage.resume());
    assert_eq!(model.outage.confirmed(3_600_000.0), None);
    // Shown again: a refresh at once, under a fresh timeout.
    model.picture(true);
    model.turn(3_600_010.0);
    assert_eq!(model.sent, [0.0, 3_600_010.0]);
    model.acknowledge(2, 3_600_050.0);
    assert!(model.reference);
}

#[test]
fn pausing_ends_an_outage_and_the_next_one_starts_from_the_first_delay() {
    let mut outage = Outage::default();
    let (now, delay) = time_out(&mut outage, 0.0);
    outage.check(None, now + delay);
    let (now, delay) = time_out(&mut outage, now + delay);
    assert_eq!(delay, 4000.0);
    assert!(outage.pause() && !outage.pause());
    assert!(!outage.parked() && !outage.may_send(true));
    // Neither the old delay nor a stale packet brings it back.
    assert_eq!(outage.check(Some(0.0), now + 100_000.0), None);
    assert!(outage.unpause() && !outage.unpause());
    assert!(outage.may_send(true) && outage.may_send(false));
    let (_, delay) = time_out(&mut outage, now + 200_000.0);
    assert_eq!(delay, RETRY_FIRST_MS);
    assert_eq!((outage.total_timeouts, outage.total_retries), (3, 1));
}
