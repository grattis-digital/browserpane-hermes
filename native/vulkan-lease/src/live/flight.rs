// SPDX-License-Identifier: AGPL-3.0-only
//! Packets written to the receiver and not yet acknowledged, oldest first.
//!
//! The acknowledgement window is how many of them there may be. One is
//! stop-and-wait. With more, each packet is a difference against the one
//! written before it, which the receiver may not have confirmed, so the
//! sender treats anything but in-order confirmations as the loss of that
//! chain and answers with a full refresh. Nothing in that argument depends on
//! the chain's length; what does is bounded here: the messages and bytes the
//! chain holds in the queues behind the sender.

use crate::require;

/// Largest acknowledgement window. The viewer remembers this many batches
/// in flight (`MAX_PENDING` in its `gpu-frame-ack.ts`).
pub(crate) const WINDOW_MAX: usize = 4;
/// Messages of one batch besides its tiles: begin, grid, scroll, video region
/// and end.
pub(crate) const BATCH_FRAMING: u32 = 5;
/// Tiles of the largest frame, 1920x1080.
const MOST_TILES: u32 = 1920u32.div_ceil(64) * 1080u32.div_ceil(64);
/// Messages that unacknowledged batches may hold together: two batches of
/// the largest frame, 1030, which is all a window of two could ever hold.
/// The gateway queues 2048 reliable messages for a viewer and closes a
/// viewer that needs more; it is sized for two such batches and room for
/// everything else on that stream, and a deeper window keeps to that. So a
/// third or fourth batch is only sent while the ones in flight are small, or
/// at a frame size where four full ones fit (1280x720: 245 messages each).
/// The same bound caps the tiles a viewer can have decoded ahead.
const MESSAGE_BUDGET: u32 = 2 * (MOST_TILES + BATCH_FRAMING);
/// Bytes that unacknowledged batches may hold together; the same gateway
/// queue is bounded to this many.
const BYTE_BUDGET: u64 = 16 * 1024 * 1024;

/// One written packet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sent {
    pub(crate) serial: u32,
    /// When its last byte was written.
    pub(crate) sent_at: f64,
    /// Upper bound of the messages it put on the stream.
    pub(crate) messages: u32,
    pub(crate) bytes: u32,
}

/// What an acknowledgement command means to the sender.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Verdict {
    /// Not for a packet in flight: it can neither advance nor reset anything.
    Stale,
    /// The receiver applied the oldest packet, which has left the flight.
    Applied(Sent),
    /// The receiver could not apply a packet in flight.
    Rejected,
    /// The receiver confirmed a packet while an older one is unconfirmed, so
    /// what the newer one was applied to is unknown.
    Gap,
}

/// The unacknowledged packets and how many of them there may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Flight {
    window: usize,
    sent: [Sent; WINDOW_MAX],
    len: usize,
}

impl Flight {
    /// The window named by a `BPANE_GPU_ACK_WINDOW` value; `None` for anything
    /// that is not exactly a supported size.
    pub(crate) fn parse_window(value: &str) -> Option<usize> {
        match value {
            "1" => Some(1),
            "2" => Some(2),
            "3" => Some(3),
            "4" => Some(4),
            _ => None,
        }
    }

    pub(crate) fn new(window: usize) -> Self {
        require!((1..=WINDOW_MAX).contains(&window));
        Self {
            window,
            sent: [Sent::default(); WINDOW_MAX],
            len: 0,
        }
    }

    pub(crate) fn window(&self) -> usize {
        self.window
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// When the oldest unacknowledged packet was written.
    pub(crate) fn oldest_sent_at(&self) -> Option<f64> {
        self.sent[..self.len].first().map(|sent| sent.sent_at)
    }

    /// Whether a packet of at most `messages` messages and `bytes` bytes may
    /// be written now. An empty flight always has room: one batch at a time is
    /// what every stage behind the sender is sized for.
    pub(crate) fn room(&self, messages: u32, bytes: u32) -> bool {
        if self.len == 0 {
            return true;
        }
        let flying = &self.sent[..self.len];
        let held_messages: u64 = flying.iter().map(|sent| u64::from(sent.messages)).sum();
        let held_bytes: u64 = flying.iter().map(|sent| u64::from(sent.bytes)).sum();
        self.len < self.window
            && held_messages + u64::from(messages) <= u64::from(MESSAGE_BUDGET)
            && held_bytes + u64::from(bytes) <= BYTE_BUDGET
    }

    /// Records a written packet as the newest in flight.
    pub(crate) fn push(&mut self, sent: Sent) {
        require!(self.len < self.window);
        require!(
            self.sent[..self.len]
                .last()
                .is_none_or(|last| last.serial < sent.serial)
        );
        self.sent[self.len] = sent;
        self.len += 1;
    }

    /// Forgets every packet in flight; their acknowledgements become stale.
    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    /// Returns to stop-and-wait until the worker restarts.
    pub(crate) fn demote(&mut self) {
        self.window = 1;
    }

    /// Applies the acknowledgement of `serial`. Only [`Verdict::Applied`]
    /// changes the flight; the caller resets it for a rejection or a gap.
    pub(crate) fn acknowledge(&mut self, serial: u32, rejected: bool) -> Verdict {
        let flying = &self.sent[..self.len];
        let Some(at) = flying.iter().position(|sent| sent.serial == serial) else {
            return Verdict::Stale;
        };
        if rejected {
            return Verdict::Rejected;
        }
        if at != 0 {
            return Verdict::Gap;
        }
        let applied = self.sent[0];
        self.sent.copy_within(1..self.len, 0);
        self.len -= 1;
        Verdict::Applied(applied)
    }
}

#[cfg(test)]
#[path = "flight_tests.rs"]
mod tests;
