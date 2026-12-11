// SPDX-License-Identifier: AGPL-3.0-only
//! The sender's account of the receiver's tile cache, for the history of
//! tiles that left the screen.
//!
//! The pixels and tokens of the history live on the GPU (the atlas and the
//! `history` array of `tail-common.glsl`). The CPU never sees them; it keeps
//! the numbers a packet needs: where the next retired tiles go, which tokens
//! are too old to reference, which are too young to keep, and where the
//! current scroll began.
//!
//! # Why a reference cannot miss
//!
//! The viewer keeps the [`VIEWER_CACHE_ENTRIES`] tiles it used last: an
//! encoded tile enters its cache, a cache reference moves an entry to the
//! fresh end, and an insertion into a full cache drops the stalest entry. A
//! full refresh empties it. The sender does not see those moves, so it
//! follows a rule that needs none of them: a packet may reference a token
//! only while the packets from the one that defined it up to the one before
//! the referencing packet encoded at most [`REACH`] tiles together.
//!
//! Take a token X defined by packet `d` and referenced by packet `s`. The
//! viewer has dropped X only if 8191 other tiles were used after X was. Every
//! tile used in that time was encoded or referenced by a packet from `d` to
//! `s`. Encoded: at most `REACH` up to `s - 1` by the rule, and at most one
//! per tile of the frame in `s` itself. Referenced and older than `d`: each
//! such token obeyed the rule in its packet, so the oldest of them and
//! everything encoded after it, up to `d - 1`, are at most `REACH` tiles. That
//! is at most `2 * REACH + CAPACITY` tiles, X among them, and the assertion
//! below keeps it under what the viewer holds. Counting a packet that never
//! arrived only makes a token expire sooner. The count runs over packets in
//! the order they are written, which is the order the viewer applies them,
//! so it holds whatever the acknowledgement window: how many of `d` to `s`
//! are unconfirmed does not change which tiles the viewer used in between.
//!
//! A refresh sets the oldest referenceable serial to its own, so nothing
//! from before it is referenced, whatever became of the refresh.
//!
//! # When an entry becomes referenceable
//!
//! A tile enters the history when it leaves the frame a packet is encoded
//! against (`retiring` in `tail-common.glsl`), never from the packet that
//! defines it. With one packet in flight that frame is acknowledged. With
//! more it is the frame of the packet written just before, however many are
//! unconfirmed; the receiver
//! applies packets in order, and after one it could not apply none but a
//! refresh. Rejection, an acknowledgement out of order, a reset, a
//! reconnect, an acknowledgement timeout and another frame size all make
//! the next packet a refresh, and a refresh empties the history. So the
//! receiver has accepted the packet that carried an entry before it applies
//! a packet that references it, and dropping or losing the packet that
//! retired a tile leaves the entry valid.

use std::collections::VecDeque;

use crate::pipeline::CAPACITY;
use crate::require;

/// Tiles the atlas holds (`HISTORY` in `tail-common.glsl`).
pub(super) const SLOTS: u32 = 1024;
/// Words of the atlas: one for each pixel of each slot.
pub(super) const ATLAS_WORDS: u32 = SLOTS * 64 * 64;
/// Entries of the viewer's tile cache (`DEFAULT_MAX_ENTRIES` in the viewer's
/// `tile-cache.ts`). Its byte bound is this many full tiles, so the count is
/// what binds.
pub(crate) const VIEWER_CACHE_ENTRIES: u32 = 8192;
/// Encoded tiles after which the sender stops referencing a token.
pub(super) const REACH: u32 = 3072;
/// How long a token must have been defined before its tile is kept when it
/// leaves the screen. The frames of an animation, of typing and of a moving
/// scroll are younger and are never copied into the atlas; a page someone
/// looked at is older.
pub(super) const SETTLE_MS: f64 = 250.0;

const _: () = assert!(SLOTS.is_power_of_two() && ATLAS_WORDS.is_power_of_two());
// See the module documentation: the tiles used between a token's definition
// and a reference to it, the token included, fit the viewer's cache.
const _: () = assert!(2 * REACH + CAPACITY < VIEWER_CACHE_ENTRIES);
/// Tiles of the largest frame, and the most bytes one tile takes in a packet
/// (`MAX_QOI_BYTES` in `tail-common.glsl` and the 22 of its element).
const MOST_TILES: u32 = 1920u32.div_ceil(64) * 1080u32.div_ceil(64);
const MOST_TILE_BYTES: u32 = 16406 + 22;
// One prefix scan carries a packet's stream bytes in 23 bits and its retired
// tiles in the nine above them (`scan_term` in `tail-common.glsl`).
const _: () = assert!(MOST_TILES * MOST_TILE_BYTES < 1 << 23 && MOST_TILES < 1 << 9);

/// What one packet's programs are told about the history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Marks {
    /// First atlas slot the packet's retired tiles take.
    pub(super) head: u32,
    /// Oldest serial whose tokens the packet may reference or retire.
    pub(super) oldest: u32,
    /// Newest serial whose tokens are old enough to retire.
    pub(super) settled: u32,
    /// First serial of the run of scroll packets that ends right before this
    /// packet; the packet's own serial if the last one did not scroll.
    pub(super) gesture: u32,
}

/// The history's bookkeeping across packets.
#[derive(Clone, Debug)]
pub(super) struct Ledger {
    reach: u32,
    settle_ms: f64,
    /// Packets younger than `settle_ms` when the last one began, oldest
    /// first: serial and the time it began.
    recent: VecDeque<(u32, f64)>,
    settled: u32,
    /// Packets that encoded tiles and are not older than `oldest`, oldest
    /// first: serial and number of tiles.
    encoded: VecDeque<(u32, u32)>,
    /// Tiles in `encoded`; at most `reach` between packets.
    total: u32,
    oldest: u32,
    head: u32,
    /// First serial of the acknowledged scroll packets in a row, if the last
    /// acknowledged packet was one.
    gesture: Option<u32>,
    /// The packet awaiting its acknowledgement and whether it scrolls.
    pending: Option<(u32, bool)>,
}

impl Ledger {
    pub(super) fn new() -> Self {
        Self::tuned(REACH, SETTLE_MS)
    }

    /// A ledger that lets tokens expire after `reach` encoded tiles and
    /// keeps tiles whose tokens are `settle_ms` old, for the evidence runs:
    /// they have to reach the limit, and they have no clock.
    pub(super) fn tuned(reach: u32, settle_ms: f64) -> Self {
        // A longer reach is not covered by the viewer's cache.
        require!(reach <= REACH && settle_ms >= 0.0);
        Self {
            reach,
            settle_ms,
            recent: VecDeque::new(),
            settled: 0,
            encoded: VecDeque::new(),
            total: 0,
            oldest: 0,
            head: 0,
            gesture: None,
            pending: None,
        }
    }

    /// The marks of the packet `serial`, which begins at `now` (milliseconds
    /// of a monotonic clock). A refresh forgets everything older.
    pub(super) fn begin(&mut self, serial: u32, refresh: bool, now: f64) -> Marks {
        while let Some(&(sent, at)) = self.recent.front() {
            if now - at < self.settle_ms {
                break;
            }
            self.settled = sent;
            self.recent.pop_front();
        }
        self.recent.push_back((serial, now));
        if refresh {
            self.encoded.clear();
            self.total = 0;
            self.oldest = serial;
            self.gesture = None;
        }
        Marks {
            head: self.head,
            oldest: self.oldest,
            settled: self.settled,
            gesture: self.gesture.unwrap_or(serial),
        }
    }

    /// Records what the packet `serial` did: it encoded `tiles` tiles, filled
    /// `retired` atlas slots and did or did not scroll.
    ///
    /// Both counts hold whatever becomes of the packet. The slots are
    /// written, and their entries come from the acknowledged frame, so they
    /// stay valid. The encoded tiles are counted as if the receiver got them,
    /// which can only make older tokens expire early.
    pub(super) fn encoded(&mut self, serial: u32, tiles: u32, retired: u32, scrolled: bool) {
        self.head = (self.head + retired) % SLOTS;
        if tiles > 0 {
            self.encoded.push_back((serial, tiles));
            self.total += tiles;
        }
        // What the next packet may reference: tokens of the packets whose
        // tiles, with all encoded after them, are within reach.
        while self.total > self.reach {
            let Some((dropped, tiles)) = self.encoded.pop_front() else {
                break;
            };
            self.total -= tiles;
            self.oldest = dropped + 1;
        }
        self.pending = Some((serial, scrolled));
    }

    /// The receiver applied the packet `serial`.
    pub(super) fn acknowledged(&mut self, serial: u32) {
        match self.pending.take() {
            Some((pending, true)) if pending == serial => {
                self.gesture.get_or_insert(serial);
            }
            _ => self.gesture = None,
        }
    }

    /// The pending packet was dropped.
    pub(super) fn dropped(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
