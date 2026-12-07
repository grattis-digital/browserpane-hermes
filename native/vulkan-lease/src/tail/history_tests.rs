// SPDX-License-Identifier: AGPL-3.0-only
//! The ledger's marks, and its rule against a model of the viewer's cache.

use std::collections::{BTreeMap, HashMap};

use super::{Ledger, Marks, REACH, SETTLE_MS, SLOTS, VIEWER_CACHE_ENTRIES};
use crate::pipeline::CAPACITY;

/// The viewer's tile cache as `tile-cache.ts` keeps it: the entries used
/// last, an insertion into a full cache dropping the stalest one first.
struct ViewerCache {
    capacity: usize,
    clock: u64,
    used: HashMap<u64, u64>,
    by_age: BTreeMap<u64, u64>,
}

impl ViewerCache {
    fn new(capacity: u32) -> Self {
        Self {
            capacity: capacity as usize,
            clock: 0,
            used: HashMap::new(),
            by_age: BTreeMap::new(),
        }
    }

    fn stamp(&mut self, token: u64) {
        self.clock += 1;
        if let Some(old) = self.used.insert(token, self.clock) {
            self.by_age.remove(&old);
        }
        self.by_age.insert(self.clock, token);
    }

    /// An encoded tile.
    fn set(&mut self, token: u64) {
        assert!(!self.used.contains_key(&token), "tokens are never reused");
        while self.used.len() >= self.capacity {
            let (_, stalest) = self.by_age.pop_first().expect("a full cache has entries");
            self.used.remove(&stalest);
        }
        self.stamp(token);
    }

    /// A cache reference; `false` is the miss that rejects a packet.
    fn get(&mut self, token: u64) -> bool {
        let held = self.used.contains_key(&token);
        if held {
            self.stamp(token);
        }
        held
    }

    fn clear(&mut self) {
        self.used.clear();
        self.by_age.clear();
    }
}

/// A sender that follows a ledger and a viewer that applies its packets.
struct Session {
    ledger: Ledger,
    viewer: ViewerCache,
    serial: u32,
    /// Every token of the session: defining serial and its number there.
    tokens: Vec<(u32, u32)>,
    references: u32,
    misses: u32,
}

fn token((serial, tile): (u32, u32)) -> u64 {
    u64::from(serial) << 32 | u64::from(tile)
}

impl Session {
    fn new(reach: u32, cache: u32) -> Self {
        Self {
            ledger: Ledger::tuned(reach, 0.0),
            viewer: ViewerCache::new(cache),
            serial: 0,
            tokens: Vec::new(),
            references: 0,
            misses: 0,
        }
    }

    /// The tokens the next packet may reference, oldest first.
    fn referenceable(&self, marks: Marks) -> &[(u32, u32)] {
        let first = self
            .tokens
            .partition_point(|(serial, _)| *serial < marks.oldest);
        &self.tokens[first..]
    }

    /// One packet: `encoded` new tiles, then the references `pick` chooses
    /// from the referenceable tokens, then `late` more new tiles before a
    /// last reference to `last`, if that is still allowed.
    fn packet(
        &mut self,
        encoded: u32,
        pick: impl Fn(&[(u32, u32)]) -> Vec<(u32, u32)>,
        (late, last): (u32, Option<(u32, u32)>),
    ) {
        self.serial += 1;
        let marks = self.ledger.begin(self.serial, false, 0.0);
        let allowed = self.referenceable(marks);
        let references = pick(allowed);
        let last = last.filter(|(serial, _)| *serial >= marks.oldest);
        let tiles = encoded + late + references.len() as u32 + u32::from(last.is_some());
        assert!(tiles <= CAPACITY, "{tiles} tiles in one packet");
        assert!(references.iter().all(|at| allowed.contains(at)));
        self.references += references.len() as u32 + u32::from(last.is_some());
        for tile in 0..encoded {
            self.viewer.set(token((self.serial, tile)));
        }
        for at in references {
            self.misses += u32::from(!self.viewer.get(token(at)));
        }
        for tile in encoded..encoded + late {
            self.viewer.set(token((self.serial, tile)));
        }
        if let Some(at) = last {
            self.misses += u32::from(!self.viewer.get(token(at)));
        }
        self.tokens
            .extend((0..encoded + late).map(|tile| (self.serial, tile)));
        self.ledger.encoded(self.serial, encoded + late, 0, false);
        self.ledger.acknowledged(self.serial);
    }

    fn refresh(&mut self) {
        self.serial += 1;
        let marks = self.ledger.begin(self.serial, true, 0.0);
        assert_eq!(marks.oldest, self.serial);
        self.viewer.clear();
        self.viewer.set(token((self.serial, 0)));
        self.tokens.push((self.serial, 0));
        self.ledger.encoded(self.serial, 1, 0, false);
        self.ledger.acknowledged(self.serial);
    }
}

fn none(_: &[(u32, u32)]) -> Vec<(u32, u32)> {
    Vec::new()
}

/// The sequence the bound in the module documentation is counted from: a
/// token X, as many older tokens referenced after it as the rule allows, as
/// many tiles encoded after it as the rule allows, and a last packet that
/// encodes all its other tiles before it references X.
fn worst_case(reach: u32, cache: u32) -> u32 {
    let mut session = Session::new(reach, cache);
    // The older tokens: with X they are exactly within reach.
    let mut older = reach - 1;
    while older > 0 {
        let tiles = older.min(CAPACITY);
        session.packet(tiles, none, (0, None));
        older -= tiles;
    }
    session.packet(1, none, (0, None));
    let x = (session.serial, 0);
    // Every older token is referenced once: nothing was encoded since X, so
    // all of them are still allowed.
    let mut next = 0;
    while next < reach as usize - 1 {
        let chunk = (CAPACITY as usize).min(reach as usize - 1 - next);
        session.packet(0, |allowed| allowed[next..next + chunk].to_vec(), (0, None));
        next += chunk;
    }
    // As many new tiles as leave X within reach.
    let mut newer = reach - 1;
    while newer > 0 {
        let tiles = newer.min(CAPACITY);
        session.packet(tiles, none, (0, None));
        newer -= tiles;
    }
    session.packet(0, none, (CAPACITY - 1, Some(x)));
    session.misses
}

#[test]
fn the_worst_case_fits_the_viewers_cache() {
    assert_eq!(worst_case(REACH, VIEWER_CACHE_ENTRIES), 0);
    // The smallest cache the rule covers, and one entry less, for the real
    // reach and for a short one: the bound is exact, not merely sufficient.
    for reach in [REACH, 600] {
        let needed = 2 * reach + CAPACITY - 2;
        assert_eq!(worst_case(reach, needed), 0, "reach {reach}");
        assert_eq!(worst_case(reach, needed - 1), 1, "reach {reach}");
        assert!(needed < VIEWER_CACHE_ENTRIES);
    }
}

/// A generator of the tests' pseudo-random choices (xorshift).
struct Random(u64);

impl Random {
    fn below(&mut self, bound: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 32) % u64::from(bound.max(1))) as u32
    }
}

#[test]
fn no_allowed_reference_misses_the_smallest_covered_cache() {
    // A short reach so that every packet works at the limit, and the
    // smallest cache the rule covers for it.
    let reach = 700;
    for seed in 1..=24u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut session = Session::new(reach, 2 * reach + CAPACITY);
        for _ in 0..400 {
            if random.below(97) == 0 {
                session.refresh();
                continue;
            }
            let encoded = match random.below(4) {
                0 => 0,
                1 => random.below(8),
                _ => random.below(CAPACITY / 2),
            };
            let wanted = random.below(CAPACITY - encoded) as usize;
            let style = random.below(3);
            let offset = random.below(u32::MAX) as usize;
            let before = session.misses;
            session.packet(
                encoded,
                |allowed| {
                    let count = wanted.min(allowed.len());
                    match style {
                        // The oldest allowed, the newest, or a stride.
                        0 => allowed[..count].to_vec(),
                        1 => allowed[allowed.len() - count..].to_vec(),
                        _ => (0..count)
                            .map(|i| allowed[(offset + i * 7) % allowed.len()])
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .collect(),
                    }
                },
                (0, None),
            );
            assert_eq!(session.misses, before, "seed {seed}");
        }
        assert!(session.references > 10_000, "seed {seed}");
    }
}

#[test]
fn tokens_expire_once_more_than_the_reach_is_encoded_after_them() {
    let mut ledger = Ledger::tuned(1000, 0.0);
    assert_eq!(ledger.begin(1, true, 0.0).oldest, 1);
    ledger.encoded(1, 400, 0, false);
    assert_eq!(ledger.begin(2, false, 0.0).oldest, 1);
    ledger.encoded(2, 600, 0, false);
    // 1000 tiles from serial 1 on: its tokens are within reach.
    assert_eq!(ledger.begin(3, false, 0.0).oldest, 1);
    ledger.encoded(3, 0, 0, false);
    assert_eq!(ledger.begin(4, false, 0.0).oldest, 1);
    ledger.encoded(4, 1, 0, false);
    // 1001: serial 1 is out, and 601 remain from serial 2 on.
    assert_eq!(ledger.begin(5, false, 0.0).oldest, 2);
    ledger.encoded(5, 510, 0, false);
    // 1111 from serial 2 on: out. Serial 3 encoded nothing, so the oldest
    // serial that matters is the one after serial 2.
    assert_eq!(ledger.begin(6, false, 0.0).oldest, 3);
    ledger.encoded(6, 510, 0, false);
    // 1021 from serial 4 on and 1020 from serial 5 on are over it as well.
    assert_eq!(ledger.begin(7, false, 0.0).oldest, 6);
}

#[test]
fn a_packet_larger_than_the_reach_expires_with_the_next_one() {
    let mut ledger = Ledger::tuned(100, 0.0);
    ledger.begin(1, true, 0.0);
    ledger.encoded(1, 240, 0, false);
    // Nothing a later packet could reference is within reach.
    assert_eq!(ledger.begin(2, false, 0.0).oldest, 2);
}

#[test]
fn a_refresh_forgets_everything_before_it() {
    let mut ledger = Ledger::new();
    ledger.begin(1, true, 0.0);
    ledger.encoded(1, 500, 0, false);
    ledger.acknowledged(1);
    ledger.begin(2, false, 0.0);
    ledger.encoded(2, 500, 300, true);
    ledger.acknowledged(2);
    let marks = ledger.begin(3, true, 0.0);
    // The slots are not given back: the programs empty them. The scroll
    // before the refresh is no run that continues.
    assert_eq!(
        marks,
        Marks {
            head: 300,
            oldest: 3,
            settled: 0,
            gesture: 3
        }
    );
    ledger.encoded(3, REACH, 0, false);
    assert_eq!(ledger.begin(4, false, 0.0).oldest, 3);
    // Whatever becomes of a refresh, the next one starts again.
    ledger.dropped();
    assert_eq!(ledger.begin(5, true, 0.0).oldest, 5);
}

#[test]
fn retired_tiles_take_the_slots_of_a_ring_whatever_becomes_of_the_packet() {
    let mut ledger = Ledger::new();
    assert_eq!(ledger.begin(1, true, 0.0).head, 0);
    ledger.encoded(1, 510, 0, false);
    ledger.acknowledged(1);
    assert_eq!(ledger.begin(2, false, 0.0).head, 0);
    ledger.encoded(2, 510, 510, false);
    // The packet is dropped; its slots are written all the same.
    ledger.dropped();
    assert_eq!(ledger.begin(3, false, 0.0).head, 510);
    ledger.encoded(3, 510, 510, false);
    ledger.acknowledged(3);
    assert_eq!(ledger.begin(4, false, 0.0).head, 1020);
    ledger.encoded(4, 0, 10, false);
    assert_eq!(ledger.begin(5, false, 0.0).head, 1030 % SLOTS);
}

#[test]
fn a_run_of_acknowledged_scroll_packets_is_marked_by_its_first() {
    let mut ledger = Ledger::new();
    ledger.begin(1, true, 0.0);
    ledger.encoded(1, 240, 0, false);
    ledger.acknowledged(1);
    // No scroll before this packet: the mark is the packet itself, so every
    // older token is from before the run.
    assert_eq!(ledger.begin(2, false, 0.0).gesture, 2);
    ledger.encoded(2, 4, 0, true);
    ledger.acknowledged(2);
    assert_eq!(ledger.begin(3, false, 0.0).gesture, 2);
    ledger.encoded(3, 4, 0, true);
    ledger.acknowledged(3);
    assert_eq!(ledger.begin(4, false, 0.0).gesture, 2);
    // A scroll packet that was dropped neither starts nor ends a run.
    ledger.encoded(4, 4, 0, true);
    ledger.dropped();
    assert_eq!(ledger.begin(5, false, 0.0).gesture, 2);
    // A packet that did not scroll ends it.
    ledger.encoded(5, 1, 0, false);
    ledger.acknowledged(5);
    assert_eq!(ledger.begin(6, false, 0.0).gesture, 6);
    // Another packet's acknowledgement is none of the pending one.
    ledger.encoded(6, 4, 0, true);
    ledger.acknowledged(5);
    assert_eq!(ledger.begin(7, false, 0.0).gesture, 7);
}

#[test]
fn a_token_settles_once_its_packet_is_old_enough() {
    let mut ledger = Ledger::new();
    // Nothing is settled before a packet is old enough, the first included.
    assert_eq!(ledger.begin(1, true, 1000.0).settled, 0);
    assert_eq!(ledger.begin(2, false, 1100.0).settled, 0);
    assert_eq!(ledger.begin(3, false, 1000.0 + SETTLE_MS - 0.5).settled, 0);
    assert_eq!(ledger.begin(4, false, 1000.0 + SETTLE_MS).settled, 1);
    // Serial 2 and 3 settle together; 4 began too recently.
    assert_eq!(ledger.begin(5, false, 1249.5 + SETTLE_MS).settled, 3);
    // A long pause settles everything before the packet that ends it.
    assert_eq!(ledger.begin(6, false, 60_000.0).settled, 5);
    assert_eq!(ledger.begin(7, false, 60_001.0).settled, 5);
    // A refresh is a packet like any other here: what it defines settles.
    assert_eq!(ledger.begin(8, true, 60_002.0).settled, 5);
    assert_eq!(ledger.begin(9, false, 60_002.0 + SETTLE_MS).settled, 8);
}

#[test]
fn an_evidence_ledger_settles_at_once_or_never() {
    let mut at_once = Ledger::tuned(REACH, 0.0);
    assert_eq!(at_once.begin(1, true, 5.0).settled, 0);
    assert_eq!(at_once.begin(2, false, 5.0).settled, 1);
    assert_eq!(at_once.begin(3, false, 5.0).settled, 2);
    let mut never = Ledger::tuned(REACH, 3_600_000.0);
    for serial in 1..=50 {
        assert_eq!(
            never
                .begin(serial, serial == 1, f64::from(serial) * 16.0)
                .settled,
            0
        );
    }
}
