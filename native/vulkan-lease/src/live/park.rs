// SPDX-License-Identifier: AGPL-3.0-only
//! What the worker does when its receiver stops acknowledging.
//!
//! A packet unacknowledged for [`ACK_TIMEOUT_MS`] makes what the receiver
//! holds unknown. The caller then drops all sender state and returns its
//! leases, as for a reset command, and the worker parks: it captures nothing
//! until one of
//!
//! - an acknowledgement arrives after all, or the receiver asks for a
//!   refresh (a join, a reset, a cache miss): it resumes at once;
//! - the retry delay has passed: it resumes anyway.
//!
//! Either way the next packet is a full refresh, which depends on nothing
//! sent before, under the same timeout, and until it is acknowledged nothing
//! else is sent. The delay starts at [`RETRY_FIRST_MS`] and doubles with
//! every timeout up to [`RETRY_MAX_MS`]. The first acknowledgement of a
//! packet written since the first timeout ends the outage; the next one
//! starts from the first delay again. A receiver that is gone closes the
//! stream, which ends the worker whether it is parked or not.
//!
//! Apart from that, the gateway may say that no viewer can see the picture
//! (`BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS`: every viewer's page is hidden, or
//! none is connected). The caller then drops all sender state as for a reset
//! and the worker is paused: nothing is captured, nothing waits for an
//! acknowledgement and nothing is retried, for as long as that lasts. Any
//! outage in progress ends with it. When a viewer can see the picture again,
//! the next packet is a full refresh and acknowledgements are timed afresh.

/// A packet unacknowledged for this long parks the sender.
pub(crate) const ACK_TIMEOUT_MS: f64 = 5000.0;
/// The first wait before a parked sender sends a full refresh anyway.
pub(crate) const RETRY_FIRST_MS: f64 = 2000.0;
/// The longest wait.
pub(crate) const RETRY_MAX_MS: f64 = 30_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    /// Acknowledgements arrive.
    Clear,
    /// Timed out: nothing is captured before `until`.
    Parked { until: f64 },
    /// Resumed: one full refresh at a time, until one is acknowledged.
    Retrying,
    /// No viewer can see the picture: nothing is captured or timed.
    Paused,
}

/// What [`Outage::check`] asks of the caller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Event {
    /// The oldest packet waited too long. The caller drops all sender state
    /// and returns its leases; nothing is captured for `delay_ms`. `timeouts`
    /// counts those of this outage, this one included.
    Parked { delay_ms: f64, timeouts: u32 },
    /// The delay has passed: the caller sends a full refresh.
    Retry { retries: u32 },
}

/// The state of an acknowledgement outage, and its counters.
#[derive(Debug)]
pub(crate) struct Outage {
    state: State,
    /// When the first timeout of the current outage happened.
    since: f64,
    /// What the next timeout of this outage parks for.
    delay_ms: f64,
    /// Timeouts of the current outage.
    timeouts: u32,
    /// Timeouts since the worker started.
    pub(crate) total_timeouts: u32,
    /// Retries after a delay since the worker started.
    pub(crate) total_retries: u32,
}

impl Default for Outage {
    fn default() -> Self {
        Self {
            state: State::Clear,
            since: 0.0,
            delay_ms: RETRY_FIRST_MS,
            timeouts: 0,
            total_timeouts: 0,
            total_retries: 0,
        }
    }
}

impl Outage {
    /// Advances to `now`, given when the oldest unacknowledged packet was
    /// written, if any.
    pub(crate) fn check(&mut self, oldest_sent_at: Option<f64>, now: f64) -> Option<Event> {
        if self.state == State::Paused {
            return None;
        }
        if oldest_sent_at.is_some_and(|sent_at| now - sent_at > ACK_TIMEOUT_MS) {
            return Some(self.park(now));
        }
        match self.state {
            State::Parked { until } if now >= until => {
                self.state = State::Retrying;
                self.total_retries += 1;
                Some(Event::Retry {
                    retries: self.total_retries,
                })
            }
            _ => None,
        }
    }

    fn park(&mut self, now: f64) -> Event {
        if self.state == State::Clear {
            self.since = now;
            self.delay_ms = RETRY_FIRST_MS;
            self.timeouts = 0;
        }
        let delay_ms = self.delay_ms;
        self.state = State::Parked {
            until: now + delay_ms,
        };
        self.delay_ms = (delay_ms * 2.0).min(RETRY_MAX_MS);
        self.timeouts += 1;
        self.total_timeouts += 1;
        Event::Parked {
            delay_ms,
            timeouts: self.timeouts,
        }
    }

    /// The receiver answered while the sender is parked: an acknowledgement
    /// after all, or a request for a refresh. Resumes at once, keeping the
    /// delays of this outage; `false` if it was not parked.
    pub(crate) fn resume(&mut self) -> bool {
        let parked = self.parked();
        if parked {
            self.state = State::Retrying;
        }
        parked
    }

    /// A packet written since the outage began was acknowledged: it is over.
    /// Returns how long it lasted from its first timeout and how many
    /// timeouts it had, if there was one.
    pub(crate) fn confirmed(&mut self, now: f64) -> Option<(f64, u32)> {
        if matches!(self.state, State::Clear | State::Paused) {
            return None;
        }
        self.state = State::Clear;
        Some((now - self.since, self.timeouts))
    }

    pub(crate) fn parked(&self) -> bool {
        matches!(self.state, State::Parked { .. })
    }

    /// No viewer can see the picture. Ends any outage; `false` if it was
    /// paused already. The caller drops all sender state.
    pub(crate) fn pause(&mut self) -> bool {
        if self.state == State::Paused {
            return false;
        }
        self.state = State::Paused;
        true
    }

    /// A viewer can see the picture again: acknowledgements are timed
    /// afresh. `false` if it was not paused.
    pub(crate) fn unpause(&mut self) -> bool {
        if self.state != State::Paused {
            return false;
        }
        self.state = State::Clear;
        true
    }

    pub(crate) fn paused(&self) -> bool {
        self.state == State::Paused
    }

    /// Whether a packet may be captured, given whether any is unacknowledged:
    /// never while parked, and after resuming only one at a time.
    pub(crate) fn may_send(&self, flight_empty: bool) -> bool {
        match self.state {
            State::Clear => true,
            State::Parked { .. } => false,
            State::Retrying => flight_empty,
            State::Paused => false,
        }
    }
}

#[cfg(test)]
#[path = "park_tests.rs"]
mod tests;
