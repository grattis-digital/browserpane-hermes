// SPDX-License-Identifier: AGPL-3.0-only
//! The tile-history evidence run (`--tail-history`): a sender that keeps the
//! tiles that leave the screen, beside one that does not, and a receiver
//! whose tile cache follows the viewer's.
//!
//! It covers a frame that leaves and returns, a scroll forward and back by
//! a whole tile and by less, a video region that comes and goes, a lost
//! packet, more frames than the atlas holds, tokens too old to
//! reference, tiles too young to keep, forced fingerprint collisions, and
//! with two packets in flight a
//! rejection, a reset, an out-of-order acknowledgement and another frame
//! size. Every applied packet is checked pixel by pixel. Nothing here is
//! timed.

use std::io::Write;

use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::painter::RootPainter;

use super::history::REACH;
use super::main::{DIMENSIONS, Display, Source};
use super::window::{Counters, FLAGS, Receiver, Sender, digest, require_refresh};
use super::{TailPacket, Variant};
use crate::live::flight::Verdict;
use crate::pipeline::Pipeline;
use crate::video::VideoRect;
use crate::{require, require_some};

/// The base frame and three pages that share no tile with it or each other.
const BASE: u32 = 0;
const PAGE: u32 = 16;
const OTHER: u32 = 17;
const THIRD: u32 = 18;
/// More pages than the atlas holds at any frame size.
const MANY: std::ops::RangeInclusive<u32> = 19..=24;
/// Two pages that only the recovery case shows.
const NEW: [u32; 2] = [25, 26];
/// The tile-scroll fixtures: the second is the first moved up by one tile
/// under a static band.
const BANDED: u32 = 12;
const SCROLLED: u32 = 13;
/// A frame of one colour: no tile of it is a cache entry.
const SOLID: u32 = 2;
/// The diagnostic flag that puts every fingerprint into one bucket and
/// accepts every candidate of the right size for comparison.
const COLLIDE: u32 = 4;
/// The base frame moved up by thirteen rows, with a patch that does not move.
const UNEVEN: u32 = 4;
/// A video region and the tiles it touches: eleven columns of six rows.
const REGION: VideoRect = VideoRect {
    x: 130,
    y: 66,
    w: 642,
    h: 362,
};
const REGION_TILES: u32 = 66;

/// A stop-and-wait sender and the receiver of its packets.
struct Link<'s, 'p> {
    tx: Sender<'s, 'p>,
    rx: Receiver,
    /// Bytes of the packets shown since it was last read.
    bytes: u64,
}

impl<'s, 'p> Link<'s, 'p> {
    fn open(source: &'s Source<'p>, variant: Variant, size: (u32, u32), history: bool) -> Self {
        Self {
            tx: Sender::open(source, variant, size, (1, history)),
            rx: Receiver::default(),
            bytes: 0,
        }
    }

    /// Sends `scenario`, has the receiver apply and check it, and confirms it.
    fn show(&mut self, scenario: u32) -> TailPacket {
        let transit = self.tx.must_send(scenario);
        self.rx.shows(&transit);
        self.tx.applied(&transit);
        self.bytes += u64::from(transit.packet.size);
        transit.packet
    }

    fn take_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.bytes)
    }
}

/// What the run reports for one frame size.
#[derive(Clone, Copy, Default)]
struct Report {
    tiles: u32,
    /// Bytes of the leave-and-return rounds, with and without the history.
    returns: (u64, u64),
    /// Bytes of the scrolls back and forth, with and without the history.
    scrolls: (u64, u64),
    packets: u32,
    refreshes: u32,
    rejected: u32,
    gaps: u32,
    digest: u64,
}

impl Report {
    /// Adds what one sender wrote.
    fn add(&mut self, counters: Counters) {
        self.packets += counters.sent;
        self.refreshes += counters.refreshes;
        self.rejected += counters.rejected;
        self.gaps += counters.gaps;
        self.digest = digest(self.digest, &counters.digest.to_le_bytes());
    }
}

/// The base frame, a page that replaces every tile of it, and the base frame
/// again, five times: the measured leave-and-return.
fn leave_and_return(kept: &mut Link<'_, '_>, plain: &mut Link<'_, '_>, tiles: u32) {
    let cold = kept.show(BASE);
    plain.show(BASE);
    require!(cold.refs == 0 && cold.retired == 0 && cold.qoi > 0);
    (kept.bytes, plain.bytes) = (0, 0);
    for round in 0..5 {
        let (page, old_page) = (kept.show(PAGE), plain.show(PAGE));
        let (base, old_base) = (kept.show(BASE), plain.show(BASE));
        // Without a history every return is encoded again.
        require!(old_page.qoi == tiles && old_base.qoi == cold.qoi);
        require!(old_page.retired == 0 && old_base.retired == 0);
        if round == 0 {
            // The page is new. It retires the base frame's encoded tiles,
            // and the base frame's return retires the page's.
            require!(page.qoi == tiles && page.refs == 0);
            require!(page.retired == cold.qoi && base.retired == tiles);
        } else {
            // Both frames are in the history: nothing is encoded, and
            // nothing is copied into the atlas a second time.
            require!(page.qoi == 0 && page.refs == tiles);
            require!(page.retired == 0 && base.retired == 0);
        }
        require!(base.qoi == 0 && base.refs == cold.qoi && base.fills == old_base.fills);
    }
}

/// One tile forward and back under a static band, twice. What the scroll
/// exposes on the way back, and on every later pass, was seen before.
fn scroll_back(kept: &mut Link<'_, '_>, plain: &mut Link<'_, '_>, tiles: u32) {
    let first = kept.show(BANDED);
    plain.show(BANDED);
    require!(first.qoi == tiles);
    let (forward, old_forward) = (kept.show(SCROLLED), plain.show(SCROLLED));
    require!(forward.scroll == 64 && old_forward.scroll == 64);
    // What the first pass exposes is new to both senders.
    require!(forward.qoi == old_forward.qoi && forward.qoi > 0 && forward.retired > 0);
    (kept.bytes, plain.bytes) = (0, 0);
    for _ in 0..2 {
        let (back, old_back) = (kept.show(BANDED), plain.show(BANDED));
        require!(back.scroll == -64 && old_back.scroll == -64);
        require!(old_back.qoi > 0 && back.qoi == 0);
        require!(back.refs == old_back.refs + old_back.qoi);
        let (again, old_again) = (kept.show(SCROLLED), plain.show(SCROLLED));
        require!(again.scroll == 64 && old_again.scroll == 64);
        require!(old_again.qoi > 0 && again.qoi == 0);
        require!(again.refs == old_again.refs + old_again.qoi);
    }
}

/// A video region appears over a page, is steady (nothing to send) and goes
/// away again. Returns the packets of its entry and of its exit.
fn video_passes(link: &mut Link<'_, '_>) -> (TailPacket, TailPacket) {
    link.show(THIRD);
    link.tx.tail.video = REGION;
    let enter = link.show(THIRD);
    require!(link.tx.send(THIRD).is_none());
    link.tx.tail.video = VideoRect::default();
    let exit = link.show(THIRD);
    (enter, exit)
}

/// The tiles a video region touches lose their tokens while it is there,
/// and its exit has to repair them. With a history they were kept when the
/// region came, and the repair is a reference each.
fn video_exit(kept: &mut Link<'_, '_>, plain: &mut Link<'_, '_>) {
    let (enter, exit) = video_passes(kept);
    let (old_enter, old_exit) = video_passes(plain);
    require!(old_enter.retired == 0 && old_exit.qoi == REGION_TILES && old_exit.refs == 0);
    require!(enter.retired == REGION_TILES && enter.qoi == 0 && enter.refs == 0);
    require!(exit.qoi == 0 && exit.refs == REGION_TILES && exit.retired == 0);
}

/// Thirteen rows forward and back, twice: a scroll that leaves every tile's
/// pixels between grid positions.
fn uneven_scroll(kept: &mut Link<'_, '_>, plain: &mut Link<'_, '_>) {
    let shown = [kept.show(BASE), plain.show(BASE)];
    require!(shown[0].scroll == 0 && shown[1].scroll == 0);
    for pass in 0..2 {
        let (forward, old_forward) = (kept.show(UNEVEN), plain.show(UNEVEN));
        require!(forward.scroll == 13 && old_forward.scroll == 13);
        // What the scroll exposes is encoded. The first packet of the run
        // keeps the frame from before it; the tiles the run itself defines
        // are not kept, so the second pass encodes them again.
        require!(forward.qoi == old_forward.qoi && forward.qoi > 0 && forward.refs == 0);
        require!((forward.retired > 0) == (pass == 0));
        let (back, old_back) = (kept.show(BASE), plain.show(BASE));
        require!(back.scroll == -13 && old_back.scroll == -13);
        // The way back ends on the frame from before the run: what it has
        // to repair are tiles of that frame, at their old positions.
        require!(old_back.qoi > 0 && back.qoi == 0 && back.refs == old_back.qoi);
        require!(back.retired == 0);
    }
}

/// A lost packet, then more frames than the atlas holds.
fn lost_and_full(kept: &mut Link<'_, '_>, tiles: u32) {
    // A packet that retires a whole frame is lost before it is written. The
    // tiles it retired were acknowledged before it, so their entries stand:
    // the next packet does not copy them again, and they are referenced.
    let shown = kept.show(OTHER);
    require!(shown.qoi == tiles);
    let lost = kept.tx.lose(THIRD);
    require!(lost.qoi == tiles && lost.retired == tiles);
    let next = kept.show(THIRD);
    require!(next.qoi == tiles && next.refs == 0 && next.retired == 0);
    let back = kept.show(OTHER);
    require!(back.qoi == 0 && back.refs == tiles);
    // The atlas is a ring. A frame it has overwritten is encoded again; one
    // it still holds is referenced.
    let mut last = 0;
    for page in MANY {
        let shown = kept.show(page);
        require!(shown.qoi == tiles && shown.refs == 0);
        last = page;
    }
    let gone = kept.show(OTHER);
    require!(gone.qoi == tiles && gone.refs == 0);
    let near = kept.show(last - 1);
    require!(near.qoi == 0 && near.refs == tiles);
}

/// A token older than the sender may reference is encoded again, although
/// the atlas still holds its tile. The reach is shortened to two frames so
/// that three frames pass it, and the receiver's cache is the smallest one
/// the rule covers for that reach.
fn expiry(source: &Source<'_>, variant: Variant, size: (u32, u32), tiles: u32) -> Counters {
    let mut link = Link::open(source, variant, size, true);
    let reach = 2 * tiles;
    link.tx.tail.tune_history(reach, 0.0);
    link.rx = Receiver::with_cache((2 * reach + tiles) as usize);
    let first = link.show(PAGE);
    require!(first.qoi == tiles);
    link.show(OTHER);
    // Two frames of encoded tiles: the first is within reach.
    let back = link.show(PAGE);
    require!(back.qoi == 0 && back.refs == tiles);
    // A third: the first frame's tokens are now too old, and after it is
    // encoded again so are the second frame's.
    link.show(THIRD);
    let expired = link.show(PAGE);
    require!(expired.qoi == tiles && expired.refs == 0);
    let also = link.show(OTHER);
    require!(also.qoi == tiles && also.refs == 0);
    // The tokens of the second encoding are within reach.
    let fresh = link.show(PAGE);
    require!(fresh.qoi == 0 && fresh.refs == tiles);
    link.tx.close()
}

/// A tile whose token is younger than the settling time is not kept when it
/// leaves, as the frames of an animation are not. Here that time is an hour.
fn transient(source: &Source<'_>, variant: Variant, size: (u32, u32), tiles: u32) -> Counters {
    let mut link = Link::open(source, variant, size, true);
    link.tx.tail.tune_history(REACH, 3_600_000.0);
    for scenario in [PAGE, OTHER, PAGE, OTHER] {
        let shown = link.show(scenario);
        require!(shown.qoi == tiles && shown.refs == 0 && shown.retired == 0);
    }
    link.tx.close()
}

/// Every fingerprint collides. With no cache entry on the screen the
/// candidates of a tile are atlas slots that hold other tiles, and only the
/// comparison with the atlas's pixels tells them apart.
fn collisions(source: &Source<'_>, variant: Variant, size: (u32, u32), tiles: u32) -> Counters {
    let mut link = Link::open(source, variant, size, true);
    for scenario in [PAGE, OTHER, SOLID] {
        link.show(scenario);
    }
    link.tx.flags = FLAGS | COLLIDE;
    let forced = link.show(PAGE);
    // Four candidates a tile, of the sixteen slots the one bucket shows:
    // a tile is referenced only if its own slot is among them.
    require!(forced.refs <= 16 && forced.qoi == tiles - forced.refs);
    link.tx.flags = FLAGS;
    // Nothing was lost: without the flag both frames are in the history.
    let other = link.show(OTHER);
    require!(other.qoi == 0 && other.refs == tiles);
    // The tiles referenced under the flag kept their old slots, and the
    // atlas is a ring: at the largest frame size the packet before reused
    // them, so those few are encoded.
    let page = link.show(PAGE);
    require!(page.qoi <= forced.refs && page.refs == tiles - page.qoi);
    link.tx.close()
}

/// Two packets in flight: references to tiles that the unconfirmed packet
/// before retired, for a returning frame and for a scroll back.
fn windowed_returns(tx: &mut Sender<'_, '_>, rx: &mut Receiver, tiles: u32) {
    let cold = tx.must_send(BASE);
    require_refresh(&cold);
    let page = tx.must_send(PAGE);
    require!(page.packet.retired == cold.packet.qoi && !tx.may_send());
    rx.shows(&cold);
    tx.applied(&cold);
    let base = tx.must_send(BASE);
    require!(base.packet.qoi == 0 && base.packet.refs == cold.packet.qoi && !tx.may_send());
    rx.shows(&page);
    tx.applied(&page);
    let again = tx.must_send(PAGE);
    require!(again.packet.qoi == 0 && again.packet.refs == tiles);
    rx.shows(&base);
    tx.applied(&base);
    rx.shows(&again);
    tx.applied(&again);

    let first = tx.must_send(BANDED);
    let forward = tx.must_send(SCROLLED);
    require!(forward.packet.scroll == 64);
    rx.shows(&first);
    tx.applied(&first);
    let back = tx.must_send(BANDED);
    require!(back.packet.scroll == -64 && back.packet.qoi == 0 && back.packet.refs > 0);
    rx.shows(&forward);
    tx.applied(&forward);
    rx.shows(&back);
    tx.applied(&back);
    require!(tx.flight.is_empty());
}

/// A rejection and a reset with two packets in flight. Each ends in a
/// refresh, after which nothing from before it is referenced.
fn windowed_recovery(tx: &mut Sender<'_, '_>, rx: &mut Receiver, tiles: u32) {
    // Two frames not shown before, so that the history holds all of the
    // first: the atlas is a ring that holds two of the largest frame, and
    // the frames before these have filled it.
    let (new, newer) = (tx.must_send(NEW[0]), tx.must_send(NEW[1]));
    require!(new.packet.qoi == tiles && newer.packet.retired == tiles);
    for transit in [&new, &newer] {
        rx.shows(transit);
        tx.applied(transit);
    }
    // The receiver lost its cache and cannot apply a packet of references
    // to the history. It rejects that one and leaves the next one alone.
    rx.client.evict();
    let miss = tx.must_send(NEW[0]);
    require!(miss.packet.qoi == 0 && miss.packet.refs == tiles);
    let after = tx.must_send(BASE);
    require!(rx.receive(&miss) == Some(true));
    require!(tx.command(miss.serial(), true) == Verdict::Rejected);
    require!(tx.flight.is_empty() && !tx.tail.pending());
    require!(rx.receive(&after).is_none());
    require!(tx.command(after.serial(), false) == Verdict::Stale);
    let repair = tx.must_send(BASE);
    require_refresh(&repair);
    rx.shows(&repair);
    tx.applied(&repair);
    // The page was in the history before the rejection. It is encoded now,
    // and the history works again from here.
    let page = tx.must_send(PAGE);
    require!(page.packet.qoi == tiles && page.packet.refs == 0);
    rx.shows(&page);
    tx.applied(&page);
    let base = tx.must_send(BASE);
    require!(base.packet.qoi == 0 && base.packet.refs == repair.packet.qoi);
    rx.shows(&base);
    tx.applied(&base);

    // A reset command between two packets in flight. The receiver applies
    // both; the sender starts again with a refresh.
    let first = tx.must_send(PAGE);
    let second = tx.must_send(BASE);
    require!(first.packet.qoi == 0 && second.packet.qoi == 0);
    tx.reset();
    rx.shows(&first);
    require!(tx.command(first.serial(), false) == Verdict::Stale);
    rx.shows(&second);
    require!(tx.command(second.serial(), false) == Verdict::Stale);
    let fresh = tx.must_send(OTHER);
    require_refresh(&fresh);
    rx.shows(&fresh);
    tx.applied(&fresh);
    let page = tx.must_send(PAGE);
    require!(page.packet.qoi == tiles && page.packet.refs == 0);
    rx.shows(&page);
    tx.applied(&page);
}

/// An acknowledgement out of order, then another frame size.
fn windowed_demotion(
    source: &Source<'_>,
    tx: &mut Sender<'_, '_>,
    rx: &mut Receiver,
    other: (u32, u32),
) {
    let tiles = tx.size.0.div_ceil(64) * tx.size.1.div_ceil(64);
    // The newer of two is confirmed first: refresh, then stop and wait,
    // with a history that starts again.
    let older = tx.must_send(OTHER);
    require!(older.packet.qoi == 0 && older.packet.refs == tiles);
    let newer = tx.must_send(PAGE);
    require!(tx.command(newer.serial(), false) == Verdict::Gap);
    require!(tx.flight.window() == 1 && tx.flight.is_empty());
    rx.shows(&older);
    rx.shows(&newer);
    let again = tx.must_send(PAGE);
    require_refresh(&again);
    require!(tx.tail.pending() && !tx.may_send());
    rx.shows(&again);
    tx.applied(&again);
    for (scenario, encoded) in [(OTHER, tiles), (PAGE, 0), (OTHER, 0)] {
        let shown = tx.must_send(scenario);
        require!(shown.packet.qoi == encoded && shown.packet.refs == tiles - encoded);
        rx.shows(&shown);
        tx.applied(&shown);
    }

    // Another frame size, as the live worker meets it: the leased frame no
    // longer matches, so it drops its state. No tile of the old size is
    // referenced at the new one.
    tx.reset();
    tx.size = other;
    source.resize(other.0, other.1);
    let tiles = other.0.div_ceil(64) * other.1.div_ceil(64);
    let resized = tx.must_send(PAGE);
    require_refresh(&resized);
    rx.shows(&resized);
    tx.applied(&resized);
    for (scenario, encoded) in [(OTHER, tiles), (PAGE, 0)] {
        let shown = tx.must_send(scenario);
        require!(shown.packet.qoi == encoded && shown.packet.refs == tiles - encoded);
        rx.shows(&shown);
        tx.applied(&shown);
    }
}

/// Every case at one frame size; `other` is the size of the resize case.
fn recall(source: &Source<'_>, variant: Variant, size: (u32, u32), other: (u32, u32)) -> Report {
    let tiles = size.0.div_ceil(64) * size.1.div_ceil(64);
    let mut report = Report {
        tiles,
        digest: 0xcbf2_9ce4_8422_2325,
        ..Report::default()
    };
    let mut kept = Link::open(source, variant, size, true);
    let mut plain = Link::open(source, variant, size, false);
    leave_and_return(&mut kept, &mut plain, tiles);
    report.returns = (kept.take_bytes(), plain.take_bytes());
    scroll_back(&mut kept, &mut plain, tiles);
    report.scrolls = (kept.take_bytes(), plain.take_bytes());
    lost_and_full(&mut kept, tiles);
    video_exit(&mut kept, &mut plain);
    uneven_scroll(&mut kept, &mut plain);
    report.add(kept.tx.close());
    report.add(plain.tx.close());
    report.add(expiry(source, variant, size, tiles));
    report.add(transient(source, variant, size, tiles));
    report.add(collisions(source, variant, size, tiles));

    let mut tx = Sender::open(source, variant, size, (2, true));
    let mut rx = Receiver::default();
    windowed_returns(&mut tx, &mut rx, tiles);
    windowed_recovery(&mut tx, &mut rx, tiles);
    windowed_demotion(source, &mut tx, &mut rx, other);
    report.add(tx.close());
    report
}

/// Runs the evidence sequence with the stages of `variant` and prints its
/// JSON document.
pub fn tail_history_main(pipeline: &Pipeline, validation: bool, variant: Variant) -> i32 {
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
        "{{\"schema\":1,\"mode\":\"vulkan-gpu-tail-history\",\"software\":{},\"validation\":{validation},\
         \"variant\":\"{}\",\"geometries\":[",
        pipeline.software,
        variant.name()
    );
    for (index, (w, h)) in DIMENSIONS.into_iter().enumerate() {
        source.resize(w, h);
        let other = DIMENSIONS[(index + 1) % DIMENSIONS.len()];
        let report = recall(&source, variant, (w, h), other);
        require!(report.rejected == 1 && report.gaps == 1 && report.refreshes == 10);
        // The history must pay for itself where content returns.
        require!(report.returns.0 * 8 < report.returns.1);
        require!(report.scrolls.0 * 2 < report.scrolls.1);
        print!(
            "{}{{\"width\":{w},\"height\":{h},\"tiles\":{},\"packets\":{},\"refreshes\":{},\
             \"rejected\":{},\"gaps\":{},\"returnBytes\":{},\"returnBytesWithoutHistory\":{},\
             \"scrollBytes\":{},\"scrollBytesWithoutHistory\":{},\"digest\":\"{:016x}\",\"pixelErrors\":0}}",
            if index == 0 { "" } else { "," },
            report.tiles,
            report.packets,
            report.refreshes,
            report.rejected,
            report.gaps,
            report.returns.0,
            report.returns.1,
            report.scrolls.0,
            report.scrolls.1,
            report.digest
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
