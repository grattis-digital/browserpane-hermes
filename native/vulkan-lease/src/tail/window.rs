// SPDX-License-Identifier: AGPL-3.0-only
//! The acknowledgement-window evidence run (`--tail-window`): a sender that
//! encodes each packet against the one it has just written, as the live
//! worker does with a window above one, and a receiver that applies packets
//! in arrival order and checks every pixel.
//!
//! It covers two packets in flight confirmed in order, an unchanged frame
//! behind an unconfirmed one, a rejection of the older of two, a reset
//! between them, stale and out-of-order acknowledgements, and a disconnect.
//! Then the same with four in flight: a rejection and an out-of-order
//! confirmation at each depth, the message budget beside a refresh, and
//! history references to tiles only unconfirmed packets carried.
//! Nothing here is timed.

use std::io::Write;

use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::painter::RootPainter;

use super::history::REACH;
use super::main::{DIMENSIONS, Display, Held, Source};
use super::{Previous, TAIL_OUTPUT_BYTES, Tail, TailClient, TailPacket, Variant, tail_transport};
use crate::live::flight::{BATCH_FRAMING, Flight, Sent, Verdict, WINDOW_MAX};
use crate::pipeline::Pipeline;
use crate::{require, require_some};

/// The live worker's packet flags: every packet carries its video region.
pub(super) const FLAGS: u32 = 16;

/// One packet on its way to the receiver.
pub(super) struct Transit {
    pub(super) packet: TailPacket,
    pub(super) scenario: u32,
    pub(super) bytes: Vec<u8>,
}

impl Transit {
    /// Whether the packet is a full refresh: it opens with the grid.
    pub(super) fn snapshot(&self) -> bool {
        self.bytes.get(5) == Some(&1)
    }

    pub(super) fn serial(&self) -> u32 {
        self.packet.serial
    }
}

/// What the run counts and reports.
#[derive(Clone, Copy, Default)]
pub(super) struct Counters {
    pub(super) sent: u32,
    pub(super) overlapped: u32,
    pub(super) unchanged: u32,
    pub(super) refreshes: u32,
    pub(super) applied: u32,
    pub(super) rejected: u32,
    pub(super) gaps: u32,
    pub(super) stale: u32,
    pub(super) digest: u64,
}

/// FNV-1a over every byte written, continued across packets.
pub(super) fn digest(seed: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(seed, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The sending side: the same use of [`Tail`] and [`Flight`] as the live
/// worker's capture and command handling, without leases or a socket.
pub(super) struct Sender<'s, 'p> {
    source: &'s Source<'p>,
    pub(super) tail: Tail,
    pub(super) flight: Flight,
    /// The image the next packet is encoded against.
    reference: Held,
    /// A written packet's image while it waits for its ACK (window of one).
    waiting: Held,
    pub(super) size: (u32, u32),
    /// The flags of the next packets: the live worker's, or with them a
    /// diagnostic one.
    pub(super) flags: u32,
    clock: f64,
    pub(super) counters: Counters,
}

impl<'s, 'p> Sender<'s, 'p> {
    /// A sender with the acknowledgement window `window`, with or without
    /// the history of tiles that left the screen.
    pub(super) fn open(
        source: &'s Source<'p>,
        variant: Variant,
        size: (u32, u32),
        (window, history): (usize, bool),
    ) -> Self {
        let mut tail = Tail::open(source.pipeline, variant, history);
        if history {
            // The run has no clock: a tile counts as settled at once.
            tail.tune_history(REACH, 0.0);
        }
        Self {
            source,
            tail,
            flight: Flight::new(window),
            reference: Held::default(),
            waiting: Held::default(),
            size,
            flags: FLAGS,
            clock: 0.0,
            counters: Counters {
                digest: 0xcbf2_9ce4_8422_2325,
                ..Counters::default()
            },
        }
    }

    /// The live worker's capture gate.
    pub(super) fn may_send(&self) -> bool {
        let (w, h) = self.tail.size();
        let messages = w.div_ceil(64) * h.div_ceil(64) + BATCH_FRAMING;
        !self.tail.pending() && self.flight.room(messages, TAIL_OUTPUT_BYTES)
    }

    fn advance(&mut self, serial: u32, current: Held) {
        require!(self.tail.ack(serial));
        self.source.release(&mut self.reference);
        self.reference = current;
    }

    /// Encodes `scenario` and loses the packet before it is written, as a
    /// worker does whose receiver's stream fails: nothing is in flight and
    /// the next packet is encoded against the same frame as this one.
    pub(super) fn lose(&mut self, scenario: u32) -> TailPacket {
        require!(self.may_send() && self.reference.image.is_held());
        let (w, h) = self.size;
        let mut current = self.source.acquire(w, h, scenario);
        let previous = Previous::Image(&mut self.reference.image);
        let pipeline = self.source.pipeline;
        let packet = self
            .tail
            .encode(pipeline, previous, &mut current.image, (w, h), self.flags);
        self.tail.reject(false);
        self.source.release(&mut current);
        packet
    }

    /// Encodes `scenario` and writes it; `None` if it changed nothing.
    pub(super) fn send(&mut self, scenario: u32) -> Option<Transit> {
        require!(self.may_send());
        let (w, h) = self.size;
        let mut current = self.source.acquire(w, h, scenario);
        let previous = if self.reference.image.is_held() {
            Previous::Image(&mut self.reference.image)
        } else {
            Previous::None
        };
        let pipeline = self.source.pipeline;
        let packet = self
            .tail
            .encode(pipeline, previous, &mut current.image, (w, h), self.flags);
        if self.tail.unchanged(&packet) {
            self.tail.reject(false);
            self.source.release(&mut current);
            self.counters.unchanged += 1;
            return None;
        }
        let (bytes, _) = tail_transport(self.tail.packet_bytes(&packet));
        self.clock += 1.0;
        self.counters.sent += 1;
        self.counters.overlapped += u32::from(!self.flight.is_empty());
        self.counters.digest = digest(self.counters.digest, &bytes);
        self.flight.push(Sent {
            serial: packet.serial,
            sent_at: self.clock,
            messages: packet.fills + packet.refs + packet.qoi + BATCH_FRAMING,
            bytes: packet.size,
        });
        if self.flight.window() > 1 {
            self.advance(packet.serial, current);
        } else {
            self.waiting = current;
        }
        let transit = Transit {
            packet,
            scenario,
            bytes,
        };
        self.counters.refreshes += u32::from(transit.snapshot());
        Some(transit)
    }

    /// Like [`Sender::send`] for a frame that must produce a packet.
    pub(super) fn must_send(&mut self, scenario: u32) -> Transit {
        require_some!(self.send(scenario))
    }

    /// The live worker's reset: the next packet is a full refresh.
    pub(super) fn reset(&mut self) {
        if self.tail.pending() {
            self.tail.reject(true);
        } else {
            self.tail.reset();
        }
        self.flight.clear();
        let (mut waiting, mut reference) = (
            std::mem::take(&mut self.waiting),
            std::mem::take(&mut self.reference),
        );
        self.source.release(&mut waiting);
        self.source.release(&mut reference);
    }

    /// The live worker's handling of one acknowledgement command.
    pub(super) fn command(&mut self, serial: u32, rejected: bool) -> Verdict {
        let verdict = self.flight.acknowledge(serial, rejected);
        match verdict {
            Verdict::Stale => self.counters.stale += 1,
            Verdict::Rejected => {
                self.counters.rejected += 1;
                self.reset();
            }
            Verdict::Gap => {
                self.counters.gaps += 1;
                self.flight.demote();
                self.reset();
            }
            Verdict::Applied(_) => {
                self.counters.applied += 1;
                if self.tail.pending() && serial == self.tail.serial() {
                    let waiting = std::mem::take(&mut self.waiting);
                    self.advance(serial, waiting);
                }
            }
        }
        verdict
    }

    /// Requires that `transit` is acknowledged as applied, in order.
    pub(super) fn applied(&mut self, transit: &Transit) {
        let verdict = self.command(transit.serial(), false);
        require!(matches!(verdict, Verdict::Applied(sent) if sent.serial == transit.serial()));
    }

    /// The end of a session, whatever is in flight.
    pub(super) fn close(mut self) -> Counters {
        self.reset();
        self.tail.close(self.source.pipeline);
        self.counters
    }
}

/// The receiving side: packets are applied in arrival order, and after one
/// that could not be applied nothing but a full refresh is.
#[derive(Default)]
pub(super) struct Receiver {
    pub(super) client: TailClient,
    awaiting_snapshot: bool,
}

impl Receiver {
    /// A receiver whose tile cache keeps `capacity` tiles instead of the
    /// viewer's number.
    pub(super) fn with_cache(capacity: usize) -> Self {
        Self {
            client: TailClient::with_cache(capacity),
            awaiting_snapshot: false,
        }
    }

    /// Applies `transit` and returns the acknowledgement the receiver sends:
    /// `Some(true)` is a rejection, `None` a packet it did not touch.
    pub(super) fn receive(&mut self, transit: &Transit) -> Option<bool> {
        if self.awaiting_snapshot && !transit.snapshot() {
            return None;
        }
        if !self.client.decode(&transit.bytes, transit.serial()) {
            self.awaiting_snapshot = true;
            return Some(true);
        }
        self.awaiting_snapshot = false;
        self.client.check(transit.scenario);
        Some(false)
    }

    /// Requires that `transit` is applied and shows its scenario.
    pub(super) fn shows(&mut self, transit: &Transit) {
        let answer = self.receive(transit);
        if answer != Some(false) {
            eprintln!(
                "tail window: packet serial={} scenario={} after serial {} not applied: {answer:?}",
                transit.serial(),
                transit.scenario,
                self.client.serial()
            );
        }
        require!(answer == Some(false));
    }
}

/// Requires a full refresh that reuses nothing.
pub(super) fn require_refresh(transit: &Transit) {
    let packet = &transit.packet;
    require!(transit.snapshot());
    require!(packet.skipped == 0 && packet.refs == 0 && packet.scroll == 0);
}

/// The whole protocol at one size; two full batches fit the queue at each.
fn protocol(source: &Source<'_>, variant: Variant, size: (u32, u32)) -> Counters {
    let mut tx = Sender::open(source, variant, size, (2, false));
    let mut rx = Receiver::default();

    // Two in flight, confirmed in order. The second one references a tile
    // that only the unconfirmed first one gave the receiver.
    let cold = tx.must_send(0);
    require_refresh(&cold);
    require!(tx.may_send());
    let copy = tx.must_send(5);
    require!(!copy.snapshot() && copy.packet.refs >= 1);
    require!(!tx.may_send()); // the window is the bound
    rx.shows(&cold);
    tx.applied(&cold);
    let restore = tx.must_send(0);
    require!(!tx.may_send());
    rx.shows(&copy);
    tx.applied(&copy);
    rx.shows(&restore);
    tx.applied(&restore);
    require!(tx.flight.is_empty());

    // A scroll against an unconfirmed frame, then a frame that changes
    // nothing: it is dropped and the one in flight is not disturbed.
    let scroll = tx.must_send(4);
    require!(scroll.packet.scroll != 0);
    require!(tx.send(4).is_none() && tx.may_send());
    let noise = tx.must_send(6);
    rx.shows(&scroll);
    tx.applied(&scroll);
    rx.shows(&noise);
    tx.applied(&noise);
    let base = tx.must_send(0);
    rx.shows(&base);
    tx.applied(&base);

    // The receiver cannot apply the older of two: it lost its cache. It
    // rejects that one and leaves the newer one, a difference against it,
    // alone. The sender drops the chain and repairs with a refresh.
    rx.client.evict();
    let miss = tx.must_send(5);
    require!(miss.packet.refs >= 1);
    let after = tx.must_send(7);
    require!(rx.receive(&miss) == Some(true));
    require!(tx.command(miss.serial(), true) == Verdict::Rejected);
    require!(tx.flight.is_empty() && !tx.tail.pending());
    require!(rx.receive(&after).is_none());
    rx.client.check(0);
    require!(tx.command(after.serial(), false) == Verdict::Stale);
    require!(tx.command(after.serial(), true) == Verdict::Stale);
    let repair = tx.must_send(7);
    require_refresh(&repair);
    rx.shows(&repair);
    tx.applied(&repair);

    // A reset command between two packets in flight. The receiver still
    // applies both; neither acknowledgement may advance or reset anything.
    let first = tx.must_send(1);
    let second = tx.must_send(2);
    tx.reset();
    rx.shows(&first);
    require!(tx.command(first.serial(), false) == Verdict::Stale);
    rx.shows(&second);
    require!(tx.command(second.serial(), false) == Verdict::Stale);
    require!(tx.command(second.serial(), true) == Verdict::Stale);
    let fresh = tx.must_send(0);
    require_refresh(&fresh);
    require!(tx.command(second.serial(), false) == Verdict::Stale);
    rx.shows(&fresh);
    tx.applied(&fresh);

    // Serials that were never sent, are long confirmed or lie ahead.
    let pixel = tx.must_send(3);
    for serial in [0, 1, fresh.serial(), pixel.serial() + 1, u32::MAX] {
        require!(tx.command(serial, false) == Verdict::Stale);
        require!(tx.command(serial, true) == Verdict::Stale);
    }
    require!(tx.may_send());
    rx.shows(&pixel);
    tx.applied(&pixel);
    require!(tx.command(pixel.serial(), false) == Verdict::Stale);

    // The newer of two is confirmed first: the receiver is not applying in
    // order, or did not confirm the older one. Refresh, then stop and wait.
    let older = tx.must_send(1);
    let newer = tx.must_send(2);
    require!(tx.command(newer.serial(), false) == Verdict::Gap);
    require!(tx.flight.window() == 1 && tx.flight.is_empty());
    rx.shows(&older);
    rx.shows(&newer);
    require!(tx.command(older.serial(), false) == Verdict::Stale);
    let again = tx.must_send(2);
    require_refresh(&again);
    require!(tx.tail.pending() && !tx.may_send());
    rx.shows(&again);
    tx.applied(&again);
    require!(!tx.tail.pending() && tx.may_send());
    let last = tx.must_send(8);
    require!(last.packet.qoi == 1 && !tx.may_send());
    rx.shows(&last);
    tx.applied(&last);
    let mut counters = tx.close();

    // A new session, whose serials start again for a receiver that starts
    // again: it disconnects with two packets in flight.
    let mut tx = Sender::open(source, variant, size, (2, false));
    let mut rx = Receiver::default();
    let cold = tx.must_send(0);
    let copy = tx.must_send(5);
    require!(!tx.may_send() && !tx.flight.is_empty());
    rx.shows(&cold);
    rx.shows(&copy);
    let session = tx.close();
    counters.sent += session.sent;
    counters.overlapped += session.overlapped;
    counters.refreshes += session.refreshes;
    counters.digest = digest(counters.digest, &session.digest.to_le_bytes());
    counters
}

/// Small changes, each different from the one before it: a square in the
/// first tile, the last pixel, a tile copied from its neighbour (a cache
/// reference) and a gradient tile.
const SMALL: [u32; 4] = [1, 3, 5, 7];

/// The largest window: four packets in flight, each a difference against the
/// one written before it. The cases of `protocol` that depend on the depth
/// are repeated at every depth: in-order confirmation, a rejection and an
/// out-of-order confirmation of each of the four. Besides, the message budget
/// beside a refresh, a disconnect and, with the history, references to tiles
/// that only unconfirmed packets gave the receiver.
fn deep(source: &Source<'_>, variant: Variant, size: (u32, u32)) -> Counters {
    let largest = size == (1920, 1080);
    let mut tx = Sender::open(source, variant, size, (WINDOW_MAX, false));
    let mut rx = Receiver::default();

    // A refresh and a difference referencing one of its tiles. A third
    // packet beside them fits the budget unless both could be full frames
    // of the largest size.
    let cold = tx.must_send(0);
    require_refresh(&cold);
    let copy = tx.must_send(5);
    require!(copy.packet.refs >= 1);
    require!(tx.may_send() != largest);
    rx.shows(&cold);
    tx.applied(&cold);
    rx.shows(&copy);
    tx.applied(&copy);

    // Four small differences in flight, confirmed in order; the window is
    // the bound and each confirmation makes room for one more.
    let chain: Vec<Transit> = [1, 3, 5, 7].map(|scenario| tx.must_send(scenario)).into();
    require!(!tx.may_send() && chain[2].packet.refs >= 1);
    for transit in &chain {
        rx.shows(transit);
        tx.applied(transit);
        require!(tx.may_send());
    }

    // The receiver cannot apply the packet at `at`: it lost its cache just
    // before. It applies nothing after it; the sender drops the chain. Each
    // chain starts from the base frame, which each repair shows again.
    let base = tx.must_send(0);
    rx.shows(&base);
    tx.applied(&base);
    for at in 0..WINDOW_MAX {
        let mut scenarios = SMALL;
        scenarios.rotate_left((SMALL.len() + 2 - at) % SMALL.len());
        require!(scenarios[at] == 5);
        let chain: Vec<Transit> = scenarios.map(|scenario| tx.must_send(scenario)).into();
        require!(chain[at].packet.refs >= 1);
        for transit in &chain[..at] {
            rx.shows(transit);
            tx.applied(transit);
        }
        rx.client.evict();
        require!(rx.receive(&chain[at]) == Some(true));
        require!(tx.command(chain[at].serial(), true) == Verdict::Rejected);
        require!(tx.flight.is_empty() && !tx.tail.pending());
        for transit in &chain[at + 1..] {
            require!(rx.receive(transit).is_none());
            require!(tx.command(transit.serial(), false) == Verdict::Stale);
        }
        rx.client.check(if at == 0 { 0 } else { scenarios[at - 1] });
        let repair = tx.must_send(0);
        require_refresh(&repair);
        rx.shows(&repair);
        tx.applied(&repair);
    }
    let mut counters = tx.close();

    // The newer of two is confirmed first, at each depth: a new worker each
    // time, because the first gap returns it to stop-and-wait.
    for at in 1..WINDOW_MAX {
        let mut tx = Sender::open(source, variant, size, (WINDOW_MAX, false));
        let mut rx = Receiver::default();
        let cold = tx.must_send(0);
        rx.shows(&cold);
        tx.applied(&cold);
        let chain: Vec<Transit> = SMALL.map(|scenario| tx.must_send(scenario)).into();
        require!(tx.command(chain[at].serial(), false) == Verdict::Gap);
        require!(tx.flight.window() == 1 && tx.flight.is_empty());
        for transit in &chain {
            rx.shows(transit);
            require!(tx.command(transit.serial(), false) == Verdict::Stale);
        }
        let again = tx.must_send(0);
        require_refresh(&again);
        require!(tx.tail.pending() && !tx.may_send());
        rx.shows(&again);
        tx.applied(&again);
        let session = tx.close();
        counters.add(&session);
    }

    // With the history: a tile leaves and returns while every packet that
    // moved it is unconfirmed, so the reference names a tile that the
    // receiver got from an unconfirmed packet. Then a disconnect with four
    // in flight.
    let mut tx = Sender::open(source, variant, size, (WINDOW_MAX, true));
    let mut rx = Receiver::default();
    let cold = tx.must_send(0);
    rx.shows(&cold);
    tx.applied(&cold);
    let chain: Vec<Transit> = [7, 0, 7, 0].map(|scenario| tx.must_send(scenario)).into();
    // The base tile and the gradient were each retired by the packet after
    // the one that showed them, and are referenced when they return.
    require!(chain[1].packet.retired >= 1 && chain[1].packet.refs >= 1);
    require!(chain[2].packet.qoi == 0 && chain[2].packet.refs >= 1);
    require!(chain[3].packet.qoi == 0 && chain[3].packet.refs >= 1);
    require!(!tx.may_send());
    for transit in &chain {
        rx.shows(transit);
        tx.applied(transit);
    }
    let last: Vec<Transit> = SMALL.map(|scenario| tx.must_send(scenario)).into();
    require!(!tx.may_send() && !tx.flight.is_empty());
    for transit in &last {
        rx.shows(transit);
    }
    let session = tx.close();
    counters.add(&session);
    counters
}

impl Counters {
    /// Adds the counts of another session and continues the digest with its.
    fn add(&mut self, other: &Counters) {
        self.sent += other.sent;
        self.overlapped += other.overlapped;
        self.unchanged += other.unchanged;
        self.refreshes += other.refreshes;
        self.applied += other.applied;
        self.rejected += other.rejected;
        self.gaps += other.gaps;
        self.stale += other.stale;
        self.digest = digest(self.digest, &other.digest.to_le_bytes());
    }
}

/// Runs the evidence sequence with the stages of `variant` and prints its
/// JSON document.
pub fn tail_window_main(pipeline: &Pipeline, validation: bool, variant: Variant) -> i32 {
    let connection = (!pipeline.software).then(LeaseConnection::connect);
    let display = connection.as_ref().map(|connection| {
        let painter = require_some!(RootPainter::create(connection.xcb()));
        Display {
            connection,
            painter,
        }
    });
    let source = Source { pipeline, display };
    print!(
        "{{\"schema\":1,\"mode\":\"vulkan-gpu-tail-window\",\"software\":{},\"validation\":{validation},\
         \"variant\":\"{}\",\"window\":2,\"deepWindow\":{WINDOW_MAX},\"geometries\":[",
        pipeline.software,
        variant.name()
    );
    for (index, (w, h)) in DIMENSIONS.into_iter().enumerate() {
        source.resize(w, h);
        let counters = protocol(&source, variant, (w, h));
        require!(counters.sent == 19 && counters.overlapped == 7);
        require!(counters.unchanged == 1 && counters.refreshes == 5);
        require!(counters.gaps == 1 && counters.rejected == 1);
        let deeper = deep(&source, variant, (w, h));
        require!(deeper.gaps == 3 && deeper.rejected == 4 && deeper.unchanged == 0);
        // The digest covers both runs, so every stage list must write the
        // same bytes in the deeper one too.
        print!(
            "{}{{\"width\":{w},\"height\":{h},\"sent\":{},\"overlapped\":{},\"unchanged\":{},\
             \"refreshes\":{},\"applied\":{},\"rejected\":{},\"gaps\":{},\"stale\":{},\
             \"deepSent\":{},\"deepOverlapped\":{},\"deepRefreshes\":{},\"deepApplied\":{},\
             \"deepRejected\":{},\"deepGaps\":{},\"deepStale\":{},\
             \"digest\":\"{:016x}\",\"pixelErrors\":0}}",
            if index == 0 { "" } else { "," },
            counters.sent,
            counters.overlapped,
            counters.unchanged,
            counters.refreshes,
            counters.applied,
            counters.rejected,
            counters.gaps,
            counters.stale,
            deeper.sent,
            deeper.overlapped,
            deeper.refreshes,
            deeper.applied,
            deeper.rejected,
            deeper.gaps,
            deeper.stale,
            digest(counters.digest, &deeper.digest.to_le_bytes())
        );
        require!(std::io::stdout().flush().is_ok());
    }
    if let Some(display) = source.display {
        display.painter.free();
    }
    drop(connection);
    require!(pipeline.validation_errors() == 0);
    println!("],\"validationErrors\":0,\"pixelErrors\":0}}");
    0
}
