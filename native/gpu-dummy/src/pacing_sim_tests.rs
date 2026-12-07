//! A producer with two back buffers, as Mesa's DRI3 loader keeps in copy mode,
//! and a consumer that acquires at its own rate, driven through the pacer the
//! way the driver's timer drives it. This models scheduling only; it says
//! nothing about a GPU.

use crate::clock::PresentClock;
use crate::pacing::{Pacer, PacingConfig, PacingStats};

const PERIOD: u64 = 16_667;
const STEP: u64 = 1_000;
const BACK_BUFFERS: usize = 2;

struct Sim {
    clock: PresentClock,
    pacer: Option<Pacer>,
    now: u64,
    /// Presents queued in the server, with when each was queued; each keeps
    /// one back buffer busy.
    queued: Vec<(u64, u64)>,
    next_begin: u64,
    /// The producer begins a frame this often.
    producer_period: u64,
    /// Begins skipped because every back buffer was busy.
    blocked: u64,
    /// Longest time from a present's queueing to its delivery.
    slowest: u64,
    /// When the driver's timer fires next, if it is armed.
    wake: Option<u64>,
    /// The consumer acquires this often, and only a frame it has not seen.
    consumer_period: Option<u64>,
    next_capture: u64,
    root_changed: bool,
    rendered: u64,
    captured: u64,
}

impl Sim {
    fn new(paced: bool, consumer_period: Option<u64>) -> Self {
        let config = PacingConfig::parse(Some(b"1"), None).unwrap().unwrap();
        Self {
            clock: PresentClock::new(0, 60).unwrap(),
            pacer: paced.then(|| Pacer::new(config)),
            now: 0,
            queued: Vec::new(),
            next_begin: 3_000,
            producer_period: PERIOD,
            blocked: 0,
            slowest: 0,
            wake: None,
            consumer_period,
            next_capture: 0,
            root_changed: false,
            rendered: 0,
            captured: 0,
        }
    }

    fn arm(&mut self) {
        let delay = match &mut self.pacer {
            Some(pacer) => pacer.delay_ms(&mut self.clock, self.now),
            None => self.clock.delay_ms(self.now),
        };
        self.wake = (delay != 0).then(|| self.now + u64::from(delay) * 1_000);
    }

    /// The producer starts a frame on its own timer (60 Hz unless changed)
    /// when a back buffer is idle, and presents it for the tick after its
    /// outstanding swaps.
    fn produce(&mut self) {
        if self.now < self.next_begin {
            return;
        }
        self.next_begin += self.producer_period;
        if self.queued.len() >= BACK_BUFFERS {
            self.blocked += 1;
            return;
        }
        let (_, msc) = self.clock.sample(self.now);
        self.rendered += 1;
        assert!(
            self.clock
                .queue(self.rendered, msc + 1 + self.queued.len() as u64)
        );
        self.queued.push((self.rendered, self.now));
        self.arm();
    }

    fn consume(&mut self) {
        let Some(period) = self.consumer_period else {
            return;
        };
        if self.now < self.next_capture || !self.root_changed {
            return;
        }
        (self.root_changed, self.next_capture) = (false, self.now + period);
        self.captured += 1;
        if let Some(pacer) = &mut self.pacer {
            pacer.acquired();
        }
        self.arm(); // The driver re-arms its timer after an acquire.
    }

    fn fire(&mut self) {
        if self.wake.is_none_or(|wake| self.now < wake) {
            return;
        }
        loop {
            let due = match &mut self.pacer {
                Some(pacer) => pacer.pop_due(&mut self.clock, self.now),
                None => self.clock.pop_due(self.now),
            };
            let Some((id, _, _)) = due else {
                break;
            };
            for (_, at) in self.queued.iter().filter(|(queued, _)| *queued == id) {
                self.slowest = self.slowest.max(self.now - at);
            }
            self.queued.retain(|(queued, _)| *queued != id);
            self.root_changed = true;
            if let Some(pacer) = &mut self.pacer {
                pacer.damaged(self.now);
            }
        }
        self.arm();
    }

    /// Runs for `seconds` and returns the frames rendered in that time.
    fn run(&mut self, seconds: u64) -> u64 {
        let (before, end) = (self.rendered, self.now + seconds * 1_000_000);
        while self.now < end {
            self.produce();
            self.consume();
            self.fire();
            self.now += STEP;
        }
        self.rendered - before
    }

    fn stats(&self) -> PacingStats {
        self.pacer.as_ref().expect("paced").stats()
    }
}

#[test]
fn without_a_consumer_the_producer_runs_at_the_refresh_rate_paced_or_not() {
    let unpaced = Sim::new(false, None).run(3);
    let paced = Sim::new(true, None).run(3);
    assert!((176..=180).contains(&unpaced), "{unpaced}");
    assert!((176..=180).contains(&paced), "{paced}");
}

#[test]
fn unpaced_a_slow_consumer_sees_a_fraction_of_the_rendered_frames() {
    let mut sim = Sim::new(false, Some(50_000));
    let rendered = sim.run(3);
    assert!((176..=180).contains(&rendered), "{rendered}");
    assert!((58..=60).contains(&sim.captured), "{}", sim.captured);
}

#[test]
fn paced_the_producer_renders_what_the_consumer_takes_plus_its_buffers() {
    for period in [20_000, 33_000, 50_000, 90_000] {
        let mut sim = Sim::new(true, Some(period));
        let rendered = sim.run(3);
        let stats = sim.stats();
        // The root frame and both back buffers may still be in flight.
        assert!(rendered <= sim.captured + 3, "{period}: {rendered}");
        assert!(rendered >= sim.captured, "{period}: {rendered}");
        assert!(
            sim.captured >= 3_000_000 / (period + 2 * STEP) - 2,
            "{period}"
        );
        assert_eq!((stats.replaced, stats.parked), (0, 0), "{period}");
    }
}

#[test]
fn paced_a_consumer_slower_than_the_hold_gets_one_extra_frame_per_hold() {
    let mut sim = Sim::new(true, Some(250_000));
    let rendered = sim.run(3);
    let stats = sim.stats();
    // Per 250 ms cycle: the acquired frame and two replaced after 100 ms each.
    assert!((33..=40).contains(&rendered), "{rendered}");
    assert!((11..=13).contains(&sim.captured), "{}", sim.captured);
    assert_eq!(stats.parked, 0);
    assert!(stats.replaced <= 2 * sim.captured + 2, "{stats:?}");
}

#[test]
fn paced_a_consumer_that_stops_costs_a_few_holds_and_then_nothing() {
    let mut sim = Sim::new(true, Some(50_000));
    sim.run(1);
    sim.consumer_period = None;
    // Four held frames of 100 ms each, then the refresh rate again.
    let stalled = sim.run(1);
    assert!((33..=45).contains(&stalled), "{stalled}");
    let free = sim.run(2);
    assert!((116..=120).contains(&free), "{free}");
    assert_eq!(sim.stats().parked, 1);
    // A consumer that resumes is paced again.
    sim.consumer_period = Some(50_000);
    sim.next_capture = sim.now;
    let (resumed, captured) = (sim.run(2), sim.captured);
    sim.run(1);
    assert!(resumed <= 45, "{resumed}");
    assert!(sim.captured > captured);
}

#[test]
fn sparse_presents_are_delivered_at_once_paced_and_by_the_next_tick_unpaced() {
    // An idle page: one present a second, a consumer that takes every change.
    // No present may wait behind the gate or find both back buffers busy.
    let mut paced = Sim::new(true, Some(20_000));
    paced.producer_period = 1_000_000;
    paced.run(10);
    let stats = paced.stats();
    assert_eq!((paced.rendered, paced.captured, paced.blocked), (10, 10, 0));
    // The first delivery precedes the consumer's first acquire, which
    // starts the statistics.
    assert_eq!((stats.delivered, stats.pulled_in), (9, 9), "{stats:?}");
    assert_eq!(
        (stats.held, stats.replaced, stats.parked),
        (0, 0, 0),
        "{stats:?}"
    );
    // One millisecond: the resolution of the server's timer.
    assert_eq!(paced.slowest, STEP);

    let mut unpaced = Sim::new(false, Some(20_000));
    unpaced.producer_period = 1_000_000;
    unpaced.run(10);
    assert_eq!(
        (unpaced.rendered, unpaced.captured, unpaced.blocked),
        (10, 10, 0)
    );
    assert!(
        unpaced.slowest > STEP && unpaced.slowest <= PERIOD + STEP,
        "{}",
        unpaced.slowest
    );
}
