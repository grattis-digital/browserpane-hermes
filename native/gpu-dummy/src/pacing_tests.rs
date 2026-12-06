use crate::clock::PresentClock;
use crate::pacing::{InvalidPacing, PARK_AFTER_HOLDS, Pacer, PacingConfig};

/// One 60 Hz period in microseconds, rounded up as the clock does.
const PERIOD: u64 = 16_667;
const HOLD: u64 = 100_000;

fn config(hold_ms: Option<&[u8]>) -> PacingConfig {
    PacingConfig::parse(Some(b"1"), hold_ms).unwrap().unwrap()
}

fn fixture() -> (PresentClock, Pacer) {
    let clock = PresentClock::new(0, 60).unwrap();
    (clock, Pacer::new(config(None)))
}

/// Delivers one frame at `now` and reports its damage, as Present does.
fn deliver(clock: &mut PresentClock, pacer: &mut Pacer, id: u64, now: u64) -> (u64, u64, u64) {
    let (_, msc) = clock.sample(now);
    assert!(clock.queue(id, msc + 1));
    let due = pacer.pop_due(clock, now).expect("deliverable");
    assert_eq!(due.0, id);
    pacer.damaged(now);
    due
}

#[test]
fn pacing_is_off_unless_exactly_enabled_and_rejects_other_spellings() {
    for hold in [None, Some(&b"100"[..]), Some(b"junk"), Some(b"")] {
        assert_eq!(PacingConfig::parse(None, hold), Ok(None));
        assert_eq!(PacingConfig::parse(Some(b"0"), hold), Ok(None));
    }
    assert_eq!(config(None).hold_ms(), 100);
    assert_eq!(config(Some(b"20")).hold_ms(), 20);
    assert_eq!(config(Some(b"500")).hold_ms(), 500);
    for pacing in [&b""[..], b"true", b"2", b"1 ", b"01", b"on", b"1\0"] {
        assert_eq!(PacingConfig::parse(Some(pacing), None), Err(InvalidPacing));
    }
    for hold in [
        &b""[..],
        b"0",
        b"19",
        b"501",
        b"1000",
        b"050",
        b"+50",
        b"50 ",
        b"5e1",
        b"50.0",
        b"\xff",
    ] {
        let parsed = PacingConfig::parse(Some(b"1"), Some(hold));
        assert_eq!(parsed, Err(InvalidPacing), "{hold:?}");
    }
}

#[test]
fn a_frame_after_an_idle_spell_does_not_wait_for_the_tick_phase() {
    let (mut clock, mut pacer) = fixture();
    // Unpaced, target 1 is due at 16.667 ms. Nothing was delivered before.
    assert!(clock.queue(1, 1));
    assert_eq!(pacer.delay_ms(&mut clock, 5_000), 1);
    assert_eq!(pacer.pop_due(&mut clock, 5_000), Some((1, 5_000, 1)));
    assert_eq!(clock.sample(5_000), (5_000, 1));
    // The next frame may not follow within a period of that delivery.
    assert!(clock.queue(2, 2));
    assert_eq!(pacer.pop_due(&mut clock, 6_000), None);
    assert_eq!(pacer.delay_ms(&mut clock, 6_000), 16);
    assert_eq!(pacer.pop_due(&mut clock, 5_000 + PERIOD - 1), None);
    let at = 5_000 + PERIOD;
    assert_eq!(pacer.pop_due(&mut clock, at), Some((2, at, 2)));
    // An event further ahead is timed for its own tick at 150 ms, and is
    // never more than the one period early that any next tick may be.
    assert!(clock.queue(3, 9));
    assert_eq!(pacer.delay_ms(&mut clock, 100_000), 50);
    assert_eq!(pacer.pop_due(&mut clock, 133_333), None);
    assert_eq!(pacer.pop_due(&mut clock, 150_000), Some((3, 150_000, 9)));
    assert_eq!(pacer.delay_ms(&mut clock, 150_000), 0);
    assert_eq!(pacer.stats().pulled_in, 2);
}

#[test]
fn the_counter_stays_within_one_tick_of_time_and_deliveries_a_period_apart() {
    let (mut clock, mut pacer) = fixture();
    let mut reference = PresentClock::new(0, 60).unwrap();
    let (mut seed, mut request_at, mut queued) = (12_345u64, 0u64, false);
    let (mut last_delivery, mut last_msc, mut delivered) = (None::<u64>, 0, 0);
    for now in (0..5_000_000).step_by(500) {
        if !queued && now >= request_at {
            let (_, msc) = clock.sample(now);
            assert!(clock.queue(now, msc + 1));
            queued = true;
        }
        if let Some((_, ust, msc)) = pacer.pop_due(&mut clock, now) {
            let (_, time_msc) = reference.sample(now);
            assert!(msc >= last_msc && msc >= time_msc && msc <= time_msc + 1);
            assert!(last_delivery.is_none_or(|last| ust - last >= PERIOD));
            (last_delivery, last_msc, delivered, queued) = (Some(ust), msc, delivered + 1, false);
            // The next request follows after 0 to 60 ms, in no fixed phase.
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            request_at = now + (seed >> 33) % 60_000;
        }
    }
    assert!(delivered > 100);
}

#[test]
fn a_frame_waits_until_the_consumer_acquired_the_previous_one() {
    let (mut clock, mut pacer) = fixture();
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 1, 0);
    assert!(clock.queue(2, 2));
    // Its tick passes at 33.334 ms, but frame 1 has not been acquired.
    assert_eq!(pacer.pop_due(&mut clock, 40_000), None);
    assert_eq!(pacer.delay_ms(&mut clock, 40_000), 60);
    assert_eq!(pacer.pop_due(&mut clock, 60_000), None);
    pacer.acquired();
    assert_eq!(pacer.delay_ms(&mut clock, 60_000), 1);
    assert_eq!(pacer.pop_due(&mut clock, 60_000), Some((2, 60_000, 3)));
    let stats = pacer.stats();
    assert_eq!((stats.acquired, stats.delivered, stats.held), (2, 2, 1));
    assert_eq!(
        (stats.held_us, stats.replaced, stats.parked),
        (20_000, 0, 0)
    );
}

#[test]
fn an_acquire_right_after_a_frame_still_keeps_deliveries_a_period_apart() {
    let (mut clock, mut pacer) = fixture();
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 1, 5_000);
    pacer.acquired();
    assert!(clock.queue(2, 2));
    assert_eq!(pacer.pop_due(&mut clock, 6_000), None);
    assert_eq!(pacer.delay_ms(&mut clock, 6_000), 16);
    assert!(pacer.pop_due(&mut clock, 5_000 + PERIOD).is_some());
}

#[test]
fn an_unacquired_frame_is_replaced_after_the_hold_and_a_silent_consumer_is_parked() {
    let (mut clock, mut pacer) = fixture();
    pacer.acquired();
    let mut now = 1_000;
    deliver(&mut clock, &mut pacer, 0, now);
    for frame in 1..=u64::from(PARK_AFTER_HOLDS) {
        let (_, msc) = clock.sample(now);
        assert!(clock.queue(frame, msc + 1));
        assert_eq!(pacer.pop_due(&mut clock, now + HOLD - 1), None);
        assert_eq!(pacer.delay_ms(&mut clock, now + HOLD - 1), 1);
        now += HOLD;
        assert_eq!(pacer.pop_due(&mut clock, now).map(|due| due.0), Some(frame));
        pacer.damaged(now);
    }
    assert_eq!(pacer.stats().replaced, u64::from(PARK_AFTER_HOLDS));
    assert_eq!(pacer.stats().parked, 1);
    // Parked: frames follow each other a period apart, as with no consumer.
    for frame in 10..20 {
        now += PERIOD;
        deliver(&mut clock, &mut pacer, frame, now);
    }
    assert_eq!(pacer.stats().held, u64::from(PARK_AFTER_HOLDS));
    assert_eq!(pacer.stats().parked, 1);
    // Its next acquire arms the gate again.
    pacer.acquired();
    now += PERIOD;
    deliver(&mut clock, &mut pacer, 20, now);
    let (_, msc) = clock.sample(now);
    assert!(clock.queue(21, msc + 1));
    assert_eq!(pacer.pop_due(&mut clock, now + PERIOD), None);
    assert_eq!(
        pacer.pop_due(&mut clock, now + HOLD).map(|due| due.0),
        Some(21)
    );
}

#[test]
fn a_change_long_after_an_unacquired_frame_does_not_wait() {
    let (mut clock, mut pacer) = fixture();
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 1, 0);
    // The consumer is busy for a second; frame 1 had its full hold.
    let (_, msc) = clock.sample(1_000_000);
    assert!(clock.queue(2, msc + 1));
    assert_eq!(pacer.delay_ms(&mut clock, 1_000_000), 1);
    assert!(pacer.pop_due(&mut clock, 1_000_000).is_some());
    assert_eq!((pacer.stats().held, pacer.stats().replaced), (0, 1));
}

#[test]
fn detaching_opens_the_gate_and_reports_the_session_once() {
    let (mut clock, mut pacer) = fixture();
    assert_eq!(pacer.detached(), None);
    // Damage before any consumer attached does not hold anything.
    pacer.damaged(0);
    deliver(&mut clock, &mut pacer, 1, 0);
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 2, 20_000);
    assert!(clock.queue(3, 3));
    assert_eq!(pacer.pop_due(&mut clock, 60_000), None);
    let stats = pacer.detached().expect("a consumer was attached");
    assert_eq!((stats.acquired, stats.delivered), (1, 1));
    assert_eq!(pacer.pop_due(&mut clock, 60_000).map(|due| due.0), Some(3));
    assert_eq!(pacer.detached(), None);
    // The next consumer starts a fresh session.
    pacer.acquired();
    assert_eq!(pacer.stats().acquired, 1);
    assert_eq!(pacer.stats().delivered, 0);
}

#[test]
fn an_aborted_event_leaves_no_timer_and_no_phantom_wait() {
    let (mut clock, mut pacer) = fixture();
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 1, 0);
    assert!(clock.queue(2, 2));
    assert_eq!(pacer.pop_due(&mut clock, 40_000), None);
    clock.abort(2);
    assert_eq!(pacer.delay_ms(&mut clock, 50_000), 0);
    assert_eq!(pacer.pop_due(&mut clock, 50_000), None);
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 3, 200_000);
    assert_eq!(pacer.stats().held, 0);
}

#[test]
fn every_wait_is_bounded_even_for_unreachable_targets_and_long_holds() {
    let mut clock = PresentClock::new(0, 60).unwrap();
    let mut pacer = Pacer::new(config(Some(b"500")));
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 1, 0);
    assert!(clock.queue(2, u64::MAX));
    for now in [0, 1, 499_999, 500_000, u64::MAX - 1, u64::MAX] {
        let delay = pacer.delay_ms(&mut clock, now);
        assert!((1..=1000).contains(&delay), "{now}: {delay}");
        assert_eq!(pacer.pop_due(&mut clock, now), None);
    }
    pacer.damaged(u64::MAX);
    assert!((1..=1000).contains(&pacer.delay_ms(&mut clock, u64::MAX)));
}

#[test]
fn statistics_are_reported_rarely_and_only_for_an_active_consumer() {
    let (mut clock, mut pacer) = fixture();
    deliver(&mut clock, &mut pacer, 1, 20_000_000);
    assert_eq!(pacer.report(20_000_000), None);
    pacer.acquired();
    assert_eq!(pacer.report(20_000_000), None);
    deliver(&mut clock, &mut pacer, 2, 20_100_000);
    let first = pacer
        .report(20_100_000)
        .expect("a delivery since attaching");
    assert_eq!((first.acquired, first.delivered), (1, 1));
    pacer.acquired();
    deliver(&mut clock, &mut pacer, 3, 21_000_000);
    assert_eq!(pacer.report(30_099_999), None);
    assert_eq!(
        pacer.report(30_100_000).map(|stats| stats.delivered),
        Some(2)
    );
    // Nothing delivered since: silent however much time passes.
    assert_eq!(pacer.report(90_000_000), None);
    assert!(pacer.detached().is_some());
    assert_eq!(pacer.report(90_000_000), None);
}
