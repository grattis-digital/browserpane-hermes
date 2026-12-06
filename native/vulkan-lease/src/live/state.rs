// SPDX-License-Identifier: AGPL-3.0-only
//! Receiver commands, lease ownership and one capture-encode-send step.

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease_wire::STATUS_OK;

use super::io::{Disconnected, live_begin, live_u32, live_u64, live_write};
use super::{Live, LiveImage, locked};
use crate::require;
use crate::tail::Previous;

const COMMAND_RESET: u8 = 0x09;
const COMMAND_ACK: u8 = 0x0e;
const COMMAND_VIDEO_HINT: u8 = 0x10;

impl Live<'_> {
    /// Destroys a held image and returns its lease to the driver.
    pub(super) fn release(&self, held: &mut LiveImage) {
        if !held.image.is_held() {
            return;
        }
        self.pipeline.image_destroy(&mut held.image);
        if let Some(mut lease) = held.lease.take() {
            self.x.release(&mut lease);
        }
    }

    /// Drops all sender state so the next capture is a full refresh.
    pub(super) fn reset(&mut self) {
        self.video_stop();
        if self.tail.pending() {
            self.tail.reject(true);
        } else {
            self.tail.reset();
        }
        let (mut current, mut acknowledged) = (
            std::mem::take(&mut self.current),
            std::mem::take(&mut self.acknowledged),
        );
        self.release(&mut current);
        self.release(&mut acknowledged);
        self.mark_dirty();
        self.parked = false;
        self.resets += 1;
    }

    /// Applies one 16-byte receiver command; `false` means a protocol error.
    pub(super) fn command(&mut self, command: &[u8; 16]) -> bool {
        if command[1] != 1 || command[15] != 0 {
            return false;
        }
        if command[0] == COMMAND_VIDEO_HINT {
            return self.video_hint(command);
        }
        if command[0] == COMMAND_RESET {
            if command[2..15].iter().any(|byte| *byte != 0) {
                return false;
            }
            self.reset();
            return true;
        }
        if command[0] != COMMAND_ACK || command[14] > 1 {
            return false;
        }
        let serial = live_u32(&command[10..]);
        if live_u64(&command[2..]) != self.epoch
            || !self.tail.pending()
            || serial != self.tail.serial()
        {
            return true; // stale ACK cannot advance ownership
        }
        if command[14] != 0 {
            self.reset();
            return true;
        }
        require!(self.tail.ack(serial));
        self.stats.ack.add(now_ms() - self.sent_at);
        let mut acknowledged = std::mem::take(&mut self.acknowledged);
        self.release(&mut acknowledged);
        self.acknowledged = std::mem::take(&mut self.current);
        self.video_ack();
        true
    }

    /// Leases the current frame, encodes it and writes the packet.
    ///
    /// On [`Disconnected`] the packet stays pending and its leases held, as
    /// for any unacknowledged packet, until the caller's final `reset`.
    pub(super) fn capture(&mut self) -> Result<(), Disconnected> {
        require!(!self.tail.pending() && !self.current.image.is_held());
        self.captured_at = now_ms();
        self.stats.wait.add(self.captured_at - self.dirty_at);
        // Acknowledge XDamage before acquisition; later changes remain pending.
        self.damage.subtract_all(self.x.xcb());
        // A failed flush surfaces as a connection error in the main loop.
        let _ = self.x.xcb().flush();
        self.dirty = false;
        let lease = self.x.acquire(STATUS_OK);
        let (w, h, generation) = (lease.wire.width, lease.wire.height, lease.wire.generation);
        require!(w >= 32 && h >= 32 && w <= 1920 && h <= 1080);
        let retained = self
            .acknowledged
            .lease
            .as_ref()
            .map(|lease| lease.wire.generation);
        let stale = retained != Some(generation) || self.tail.size() != (w, h);
        if self.acknowledged.image.is_held() && stale {
            self.video_stop();
            self.tail.reset();
            let mut acknowledged = std::mem::take(&mut self.acknowledged);
            self.release(&mut acknowledged);
        }
        self.current.image = self.pipeline.image_import(&lease);
        self.current.lease = Some(lease);
        self.tail.video = self.video_select(w, h);
        let previous = if self.acknowledged.image.is_held() {
            Previous::Image(&mut self.acknowledged.image)
        } else {
            Previous::None
        };
        let acquired = now_ms();
        let packet = self
            .tail
            .encode(self.pipeline, previous, &mut self.current.image, (w, h), 16);
        let encoded = now_ms();
        self.stats.acquire.add(acquired - self.captured_at);
        self.stats.source.add(packet.source_ms);
        self.stats.encode.add(encoded - acquired);
        if self.tail.unchanged(&packet) {
            // Nothing for the receiver to apply, so nothing to acknowledge: a
            // packet here would hold the next real change back for a round trip.
            self.tail.reject(false);
            let mut current = std::mem::take(&mut self.current);
            self.release(&mut current);
            self.unchanged += 1;
            self.stats.unchanged += 1;
            return Ok(());
        }
        {
            let _output = locked(&self.shared.output);
            live_begin(self.epoch, packet.serial)?;
            // Only final encoded bytes cross the process boundary. The GPU span stays
            // owned and immutable until a matching applied-frame ACK or explicit reset.
            live_write(self.tail.packet_bytes(&packet))?;
        }
        self.sent_at = now_ms();
        self.stats.write.add(self.sent_at - encoded);
        self.stats.sent += 1;
        self.stats.bytes += u64::from(packet.size);
        self.frames += 1;
        Ok(())
    }
}
