//! Opt-in pacing of Present deliveries by the frame-lease consumer.
//!
//! Unpaced, a queued Present event is delivered on its tick whether or not
//! anyone captured the frame it replaces. A [`Pacer`] changes three things:
//!
//! - **Gate.** While a consumer is attached and the root holds a frame it has
//!   not acquired, the next event waits until the consumer acquires, or until
//!   that frame has been on the root for the hold time.
//! - **Park.** A consumer that let [`PARK_AFTER_HOLDS`] frames in a row be
//!   replaced counts as parked: nothing waits until it acquires again. A
//!   consumer that never attached, or detached, never makes anything wait.
//! - **Pull-in.** An event waiting for the very next tick is delivered at once
//!   when a full period has passed since the previous delivery, so a frame
//!   after an idle spell is not held back for the tick's phase.
//!
//! Every wait has a deadline, so no input sequence stops deliveries. The
//! pacer never touches lease slots or tokens; it only observes acquisitions.

use crate::clock::PresentClock;

/// Frames replaced in a row without an acquire before the consumer is parked.
pub const PARK_AFTER_HOLDS: u32 = 4;
const DEFAULT_HOLD_MS: u32 = 100;
const HOLD_MS: core::ops::RangeInclusive<u32> = 20..=500;
const REPORT_EVERY_US: u64 = 10_000_000;

/// The pacing variables hold something other than their documented values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidPacing;

/// Settings from `BPANE_GPU_PRESENT_PACING` and `BPANE_GPU_PRESENT_HOLD_MS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacingConfig {
    hold_ms: u32,
}

/// A whole number of at most three digits without sign, space or leading zero.
fn whole(value: &[u8]) -> Option<u32> {
    let [b'1'..=b'9', rest @ ..] = value else {
        return None;
    };
    if rest.len() > 2 || !rest.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let digits = value.iter().map(|digit| u32::from(digit - b'0'));
    Some(digits.fold(0, |sum, digit| sum * 10 + digit))
}

impl PacingConfig {
    /// `Ok(None)` when `pacing` is unset or `0`, whatever `hold_ms` says.
    /// `1` enables pacing with a hold of 20–500 ms, 100 ms when unset.
    ///
    /// # Errors
    /// Any other spelling of either value is rejected, not defaulted.
    pub fn parse(
        pacing: Option<&[u8]>,
        hold_ms: Option<&[u8]>,
    ) -> Result<Option<Self>, InvalidPacing> {
        match pacing {
            None | Some(b"0") => return Ok(None),
            Some(b"1") => {}
            Some(_) => return Err(InvalidPacing),
        }
        let hold_ms = match hold_ms {
            None => DEFAULT_HOLD_MS,
            Some(value) => whole(value)
                .filter(|hold| HOLD_MS.contains(hold))
                .ok_or(InvalidPacing)?,
        };
        Ok(Some(Self { hold_ms }))
    }

    /// Longest time one frame can make the next one wait, in milliseconds.
    pub fn hold_ms(self) -> u32 {
        self.hold_ms
    }
}

/// What happened while one consumer was attached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PacingStats {
    /// Frames the consumer acquired.
    pub acquired: u64,
    /// Present events delivered.
    pub delivered: u64,
    /// Of those, delivered ahead of their time-derived tick.
    pub pulled_in: u64,
    /// Of those, delivered after waiting behind the gate.
    pub held: u64,
    /// Total time they waited behind the gate, in microseconds.
    pub held_us: u64,
    /// Of those, delivered over a frame the consumer had not acquired.
    pub replaced: u64,
    /// Times the consumer was declared parked.
    pub parked: u64,
}

/// Decides when the queued events of a [`PresentClock`] are delivered.
pub struct Pacer {
    hold_us: u64,
    consumer: bool,
    /// Since when the root holds a frame the consumer has not acquired.
    uncaptured_since: Option<u64>,
    replaced_in_a_row: u32,
    last_delivery_us: Option<u64>,
    /// Since when a queued event has been waiting behind the gate.
    waiting_since: Option<u64>,
    stats: PacingStats,
    /// When `report` last returned statistics, and the deliveries it counted.
    reported: (u64, u64),
}

impl Pacer {
    /// A pacer with no consumer attached: it only pulls ticks in.
    pub fn new(config: PacingConfig) -> Self {
        Self {
            hold_us: u64::from(config.hold_ms) * 1000,
            consumer: false,
            uncaptured_since: None,
            replaced_in_a_row: 0,
            last_delivery_us: None,
            waiting_since: None,
            stats: PacingStats::default(),
            reported: (0, 0),
        }
    }

    /// The consumer acquired the frame on the root; the first call attaches it.
    pub fn acquired(&mut self) {
        if !self.consumer {
            self.consumer = true;
            self.stats = PacingStats::default();
            self.reported.1 = 0;
        }
        self.uncaptured_since = None;
        self.replaced_in_a_row = 0;
        self.stats.acquired += 1;
    }

    /// The consumer is gone. Returns its statistics, or `None` if none was
    /// attached. Nothing waits until another consumer acquires.
    pub fn detached(&mut self) -> Option<PacingStats> {
        let stats = self.consumer.then_some(self.stats);
        self.consumer = false;
        self.uncaptured_since = None;
        self.replaced_in_a_row = 0;
        stats
    }

    /// The root's pixels changed at `now_us`.
    pub fn damaged(&mut self, now_us: u64) {
        if self.consumer {
            self.uncaptured_since.get_or_insert(now_us);
        }
    }

    /// Statistics since the consumer attached.
    pub fn stats(&self) -> PacingStats {
        self.stats
    }

    /// The same statistics for a log line: at most once in ten seconds, and
    /// only while a consumer is attached and events were delivered since the
    /// previous one, so an idle display stays silent.
    pub fn report(&mut self, now_us: u64) -> Option<PacingStats> {
        let (at, delivered) = self.reported;
        if !self.consumer
            || self.stats.delivered == delivered
            || now_us.saturating_sub(at) < REPORT_EVERY_US
        {
            return None;
        }
        self.reported = (now_us, self.stats.delivered);
        Some(self.stats)
    }

    /// Until when the next delivery has to wait, if it has to.
    fn hold_until(&self, now_us: u64) -> Option<u64> {
        if !self.consumer || self.replaced_in_a_row >= PARK_AFTER_HOLDS {
            return None;
        }
        let until = self.uncaptured_since?.saturating_add(self.hold_us);
        (now_us < until).then_some(until)
    }

    /// Whether a full period has passed since the previous delivery.
    fn may_pull_in(&self, clock: &PresentClock, now_us: u64) -> bool {
        self.last_delivery_us
            .is_none_or(|last| now_us.saturating_sub(last) >= clock.period_us())
    }

    fn delivered(&mut self, now_us: u64) {
        if let Some(since) = self.waiting_since.take() {
            self.stats.held += 1;
            self.stats.held_us += now_us.saturating_sub(since);
        }
        if self.consumer && self.uncaptured_since.is_some() {
            // The frame on the root was never acquired; this one replaces it
            // and starts its own hold.
            self.uncaptured_since = Some(now_us);
            self.stats.replaced += 1;
            self.replaced_in_a_row = self.replaced_in_a_row.saturating_add(1);
            if self.replaced_in_a_row == PARK_AFTER_HOLDS {
                self.stats.parked += 1;
            }
        }
        self.last_delivery_us = Some(now_us);
        self.stats.delivered += 1;
    }

    /// Removes the next event to deliver at `now_us` as `(id, ust, msc)`.
    pub fn pop_due(&mut self, clock: &mut PresentClock, now_us: u64) -> Option<(u64, u64, u64)> {
        let (ust, _) = clock.sample(now_us);
        if self.hold_until(ust).is_some() {
            if clock.delay_ms(ust) != 0 {
                self.waiting_since.get_or_insert(ust);
            }
            return None;
        }
        let pulled = self.may_pull_in(clock, ust) && clock.pull_in(ust);
        let due = clock.pop_due(ust)?;
        self.stats.pulled_in += u64::from(pulled);
        self.delivered(ust);
        Some(due)
    }

    /// Milliseconds until `pop_due` should run again (1–1000), or 0 when
    /// nothing is queued.
    pub fn delay_ms(&mut self, clock: &mut PresentClock, now_us: u64) -> u32 {
        let tick = clock.delay_ms(now_us);
        if tick == 0 {
            self.waiting_since = None;
            return 0;
        }
        let (ust, _) = clock.sample(now_us);
        if let Some(until) = self.hold_until(ust) {
            self.waiting_since.get_or_insert(ust);
            let hold = (until - ust).div_ceil(1000).min(1000) as u32;
            return tick.max(hold);
        }
        if !clock.awaits_next_tick(ust) {
            return tick;
        }
        // The next tick may start as soon as a period has passed since the
        // previous delivery, which can be before its time-derived moment.
        let pull = self.last_delivery_us.map_or(0, |last| {
            last.saturating_add(clock.period_us())
                .saturating_sub(ust)
                .div_ceil(1000)
        });
        tick.min(pull.clamp(1, 1000) as u32)
    }
}
