// SPDX-License-Identifier: AGPL-3.0-only
//! Receiver commands, lease ownership and one capture-encode-send step.

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease_wire::STATUS_OK;

use super::flight::{BATCH_FRAMING, Sent, Verdict};
use super::io::{Disconnected, live_begin, live_u32, live_u64, live_write};
use super::{Live, LiveImage, locked};
use crate::require;
use crate::tail::{Previous, TAIL_OUTPUT_BYTES};

const COMMAND_RESET: u8 = 0x09;
const COMMAND_ACK: u8 = 0x0e;
const COMMAND_VIDEO_HINT: u8 = 0x10;
/// From the host, for the gateway: third byte 1 when no viewer can see the
/// picture, 0 when one can again (see `park.rs`).
const COMMAND_PICTURE: u8 = 0x11;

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

    /// Drops all sender state so the next capture is a full refresh. Whether
    /// the sender is parked is the caller's decision.
    pub(super) fn reset(&mut self) {
        self.video_stop();
        if self.tail.pending() {
            self.tail.reject(true);
        } else {
            self.tail.reset();
        }
        self.flight.clear();
        let (mut current, mut acknowledged) = (
            std::mem::take(&mut self.current),
            std::mem::take(&mut self.acknowledged),
        );
        self.release(&mut current);
        self.release(&mut acknowledged);
        self.mark_dirty();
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
        if command[0] == COMMAND_PICTURE {
            if command[2] > 1 || command[3..15].iter().any(|byte| *byte != 0) {
                return false;
            }
            self.picture(command[2] == 0);
            return true;
        }
        if command[0] == COMMAND_RESET {
            if command[2..15].iter().any(|byte| *byte != 0) {
                return false;
            }
            self.reset();
            if self.outage.resume() {
                eprintln!("GPU tail: refresh requested while parked; full refresh now");
            }
            return true;
        }
        if command[0] != COMMAND_ACK || command[14] > 1 {
            return false;
        }
        let serial = live_u32(&command[10..]);
        if live_u64(&command[2..]) != self.epoch {
            return true; // stale ACK cannot advance ownership
        }
        match self.flight.acknowledge(serial, command[14] != 0) {
            // Nor can one for a packet no longer in flight. But one that
            // arrives while parked shows that the receiver is there: the
            // refresh that follows depends on nothing sent before.
            Verdict::Stale => {
                if self.outage.resume() {
                    self.mark_dirty();
                    eprintln!(
                        "GPU tail: acknowledgement of {serial} after its timeout; full refresh now"
                    );
                }
            }
            Verdict::Rejected => self.reset(),
            Verdict::Gap => {
                // An in-order receiver confirms the older packet first. This
                // one did not, so what it drew the newer packet onto is
                // unknown: refresh, and stop sending ahead of it.
                self.flight.demote();
                self.reset();
                eprintln!("GPU tail: acknowledgement out of order; window 1 until restart");
            }
            Verdict::Applied(sent) => {
                let now = now_ms();
                self.stats.ack.add(now - sent.sent_at);
                if let Some((outage_ms, timeouts)) = self.outage.confirmed(now) {
                    eprintln!(
                        "GPU tail: acknowledged again {outage_ms:.0} ms after the first timeout ({timeouts} timeouts)"
                    );
                }
                // A packet that waited for this is still pending; one that
                // was chained became the reference when it was written.
                if self.tail.pending() && serial == self.tail.serial() {
                    self.advance(serial);
                    self.video_ack();
                }
            }
        }
        true
    }

    /// Pauses the sender while no viewer can see the picture, and resumes it
    /// with a full refresh when one can again.
    fn picture(&mut self, wanted: bool) {
        if !wanted && self.outage.pause() {
            // Nothing in flight is awaited any more, and every lease returns.
            self.reset();
            eprintln!(
                "GPU tail: no viewer can see the picture; paused, nothing captured or awaited"
            );
        } else if wanted && self.outage.unpause() {
            // Damage noted while paused does not count as waiting.
            self.dirty = false;
            self.mark_dirty();
            eprintln!("GPU tail: a viewer can see the picture again; full refresh now");
        }
    }

    /// Makes the newest packet what the next one is encoded against and
    /// returns the lease of the image it replaces.
    fn advance(&mut self, serial: u32) {
        require!(self.tail.ack(serial));
        let mut acknowledged = std::mem::take(&mut self.acknowledged);
        self.release(&mut acknowledged);
        self.acknowledged = std::mem::take(&mut self.current);
    }

    /// Whether a packet may be captured now: none waits for its ACK as the
    /// reference, and the largest packet of this frame size fits the window.
    pub(super) fn may_capture(&self) -> bool {
        let (width, height) = self.tail.size();
        let messages = width.div_ceil(64) * height.div_ceil(64) + BATCH_FRAMING;
        !self.tail.pending() && self.flight.room(messages, TAIL_OUTPUT_BYTES)
    }

    /// Leases the current frame, encodes it and writes the packet.
    ///
    /// The packet then waits for its ACK before anything is encoded against
    /// it. With an acknowledgement window above one, a packet without a video
    /// region is chained instead: it becomes the reference at once, so the
    /// next frame can be encoded and written while this one is in flight.
    ///
    /// On [`Disconnected`] the packet stays pending and its leases held, as
    /// for any unacknowledged packet, until the caller's final `reset`.
    pub(super) fn capture(&mut self) -> Result<(), Disconnected> {
        require!(self.may_capture() && !self.current.image.is_held());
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
            // The refresh that follows replaces whatever is still in flight.
            self.flight.clear();
            let mut acknowledged = std::mem::take(&mut self.acknowledged);
            self.release(&mut acknowledged);
        }
        self.current.image = self.pipeline.image_import(&lease);
        self.current.lease = Some(lease);
        self.tail.video = self.video_select(w, h);
        self.gate
            .capture(self.desired_video.w != 0, self.video_refusal);
        // The ACK of the packet that carries a video region authorizes the
        // video worker, and the ACK of its repair ends that: both stay gated.
        let chained =
            self.flight.window() > 1 && self.tail.video.w == 0 && self.tail.acked_video().w == 0;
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
        let sent_at = now_ms();
        self.stats.write.add(sent_at - encoded);
        self.stats.sent += 1;
        self.stats.bytes += u64::from(packet.size);
        self.frames += 1;
        if let Some(overlapped) = self.stats.overlapped.as_mut() {
            *overlapped += u32::from(!self.flight.is_empty());
        }
        if let Some((references, retired)) = self.stats.history.as_mut() {
            *references = references.saturating_add(packet.refs);
            *retired = retired.saturating_add(packet.retired);
        }
        self.flight.push(Sent {
            serial: packet.serial,
            sent_at,
            messages: packet.fills + packet.refs + packet.qoi + BATCH_FRAMING,
            bytes: packet.size,
        });
        if chained {
            // Any rejection, gap, reset or timeout while this is in flight
            // drops the whole chain for a full refresh, so nothing has to
            // remember the state before it.
            self.advance(packet.serial);
        }
        Ok(())
    }
}
