//! Synthetic vblank follows monotonic time, never VNC-client activity or polling.

const CAPACITY: usize = 256;

#[derive(Clone, Copy)]
struct Event {
    id: u64,
    target: u64,
}

/// Bounded queue of Present events on a virtual vertical-blank counter.
pub struct PresentClock {
    epoch_us: u64,
    last_us: u64,
    hz: u32,
    /// Lowest counter value reported. Zero unless a tick was pulled in, and
    /// then at most one ahead of the value derived from time.
    floor_msc: u64,
    events: [Option<Event>; CAPACITY],
}

impl PresentClock {
    /// Creates a clock counting from `epoch_us`; `None` outside 30–120 Hz.
    pub fn new(epoch_us: u64, hz: u32) -> Option<Self> {
        (30..=120).contains(&hz).then_some(Self {
            epoch_us,
            last_us: epoch_us,
            hz,
            floor_msc: 0,
            events: [None; CAPACITY],
        })
    }

    /// Returns `(ust, msc)` for `now_us`; neither value ever decreases.
    pub fn sample(&mut self, now_us: u64) -> (u64, u64) {
        // A regressing clock cannot send an event early or decrease MSC.
        self.last_us = self.last_us.max(now_us);
        let elapsed = u128::from(self.last_us - self.epoch_us);
        let msc = (elapsed * u128::from(self.hz) / 1_000_000) as u64;
        (self.last_us, msc.max(self.floor_msc))
    }

    /// One refresh period in microseconds, rounded up.
    pub fn period_us(&self) -> u64 {
        1_000_000u64.div_ceil(u64::from(self.hz))
    }

    /// Queues `id` for `target` MSC; `false` when full or `id` is already queued.
    pub fn queue(&mut self, id: u64, target: u64) -> bool {
        if self.events.iter().flatten().any(|event| event.id == id) {
            return false;
        }
        match self.events.iter_mut().find(|entry| entry.is_none()) {
            Some(slot) => {
                *slot = Some(Event { id, target });
                true
            }
            None => false,
        }
    }

    /// Removes `id` if queued; idempotent.
    pub fn abort(&mut self, id: u64) {
        for slot in &mut self.events {
            if slot.is_some_and(|event| event.id == id) {
                *slot = None;
                return;
            }
        }
    }

    /// The lowest queued target, if any event is queued.
    fn earliest_target(&self) -> Option<u64> {
        self.events.iter().flatten().map(|event| event.target).min()
    }

    /// Whether the earliest queued event waits for exactly the tick after
    /// the current one.
    pub fn awaits_next_tick(&mut self, now_us: u64) -> bool {
        let (_, msc) = self.sample(now_us);
        self.earliest_target()
            .is_some_and(|target| msc.checked_add(1) == Some(target))
    }

    /// Starts the next tick at `now_us` instead of at its time-derived moment
    /// when the earliest queued event waits for exactly that tick; `true` if
    /// it did. Later ticks keep their times, so the counter is never more
    /// than one ahead of time as long as calls are at least a period apart.
    pub fn pull_in(&mut self, now_us: u64) -> bool {
        if !self.awaits_next_tick(now_us) {
            return false;
        }
        let (_, msc) = self.sample(now_us);
        self.floor_msc = msc.saturating_add(1);
        true
    }

    /// Removes the earliest event due at `now_us` as `(id, ust, msc)`.
    pub fn pop_due(&mut self, now_us: u64) -> Option<(u64, u64, u64)> {
        let (ust, msc) = self.sample(now_us);
        let (index, _) = self
            .events
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.map(|event| (index, event)))
            .filter(|(_, event)| event.target <= msc)
            .min_by_key(|(_, event)| event.target)?;
        let event = self.events[index].take()?;
        Some((event.id, ust, msc))
    }

    /// Milliseconds until the next event (1–1000), or 0 when nothing is queued.
    pub fn delay_ms(&mut self, now_us: u64) -> u32 {
        let (ust, msc) = self.sample(now_us);
        let Some(target) = self.earliest_target() else {
            return 0; // No idle timer: an idle display should not wake at 60 Hz.
        };
        if target <= msc {
            return 1; // Due already, also when its tick was pulled in.
        }
        let due = u128::from(target)
            .saturating_mul(1_000_000)
            .div_ceil(u128::from(self.hz))
            + u128::from(self.epoch_us);
        let delay = due.saturating_sub(u128::from(ust)).div_ceil(1000);
        // Xorg timers use milliseconds; a finite recheck also bounds huge targets.
        delay.clamp(1, 1000) as u32
    }
}
