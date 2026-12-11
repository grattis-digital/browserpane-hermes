// SPDX-License-Identifier: AGPL-3.0-only
//! Transactional receiving-side test peer. Never used by the GPU sender.
//!
//! Its tile cache follows the viewer's (`tile-cache.ts`): as many entries,
//! an encoded tile enters at the fresh end, a cache reference moves its
//! entry there, an insertion into a full cache drops the stalest entry, and
//! a full refresh empties it. A reference to a dropped entry rejects the
//! packet, as the viewer's cache miss does.

use std::collections::{HashMap, HashSet, VecDeque};

use super::history::VIEWER_CACHE_ENTRIES;
use super::qoi_decode;
use crate::fixture::fixture_color;
use crate::require;
use crate::video::{VideoRect, rect_valid};

const CACHE_ENTRIES: usize = VIEWER_CACHE_ENTRIES as usize;
const PENDING_TILES: usize = 512;

fn u16_at(bytes: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32_at(bytes, at)) | (u64::from(u32_at(bytes, at + 4)) << 32)
}

struct ClientTile {
    token: u64,
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

/// The receiver: last complete canvas, tile cache and accepted serial.
pub struct TailClient {
    width: u32,
    height: u32,
    serial: u32,
    canvas: Option<Vec<u32>>,
    /// The cached tiles by token.
    cache: HashMap<u64, ClientTile>,
    /// Their tokens, the least recently used first.
    order: VecDeque<u64>,
    /// Tiles the cache keeps.
    capacity: usize,
    video: VideoRect,
}

impl Default for TailClient {
    fn default() -> Self {
        Self::with_cache(CACHE_ENTRIES)
    }
}

/// A packet being applied to a copy of the canvas; committed only if complete.
struct Transaction<'c> {
    client: &'c TailClient,
    serial: u32,
    width: u32,
    height: u32,
    canvas: Option<Vec<u32>>,
    pending: Vec<ClientTile>,
    /// The cache order as the packet's elements leave it, one by one: an
    /// element can reference only what the elements before it left cached.
    order: VecDeque<u64>,
    video: VideoRect,
    reset: bool,
    ended: bool,
    scrolled: bool,
}

impl Transaction<'_> {
    fn find(&self, token: u64) -> Option<&ClientTile> {
        if !self.order.contains(&token) {
            return None;
        }
        let pending = self.pending.iter().find(|tile| tile.token == token);
        pending.or_else(|| self.client.cache.get(&token))
    }

    /// A cache reference makes its entry the most recently used.
    fn touch(&mut self, token: u64) {
        if let Some(at) = self.order.iter().position(|held| *held == token) {
            self.order.remove(at);
            self.order.push_back(token);
        }
    }

    /// An encoded tile enters the cache; a full cache drops its stalest.
    fn insert(&mut self, token: u64) {
        while self.order.len() >= self.client.capacity {
            self.order.pop_front();
        }
        self.order.push_back(token);
    }

    fn refresh(&mut self, data: &[u8], at: usize) -> Option<()> {
        if at != 16 || data.len() != 11 || u16_at(data, 1) != 64 {
            return None;
        }
        let (w, h) = (u16_at(data, 7), u16_at(data, 9));
        let sized = (32..=1920).contains(&w) && (32..=1080).contains(&h);
        if !sized || u16_at(data, 3) != w.div_ceil(64) || u16_at(data, 5) != h.div_ceil(64) {
            return None;
        }
        (self.width, self.height) = (w, h);
        self.canvas = Some(vec![0; (w * h) as usize]);
        self.reset = true;
        self.order.clear();
        Some(())
    }

    fn scroll(&mut self, data: &[u8]) -> Option<()> {
        let (w, h) = (self.width as usize, self.height as usize);
        if data.len() != 11 || self.scrolled || self.reset {
            return None;
        }
        let whole = u16_at(data, 1) == 0 && u16_at(data, 5) == 0;
        if !whole || u16_at(data, 7) as usize != h || u16_at(data, 9) as usize != w {
            return None;
        }
        let dy = i32::from(u16_at(data, 3) as u16 as i16);
        if dy == 0 || !(-64..=64).contains(&dy) {
            return None;
        }
        let canvas = self.canvas.as_mut()?;
        let old = canvas.clone();
        for y in 0..h {
            let source = y as i32 + dy;
            if source >= 0 && (source as usize) < h {
                let source = source as usize * w;
                canvas[y * w..(y + 1) * w].copy_from_slice(&old[source..source + w]);
            }
        }
        self.scrolled = true;
        Some(())
    }

    fn tile(&mut self, data: &[u8]) -> Option<()> {
        let (tag, n) = (data[0], data.len());
        let shaped = match tag {
            2 => n == 13,
            3 => n == 9,
            4 => n >= 40,
            _ => false,
        };
        let (x, y) = (u16_at(data, 1) * 64, u16_at(data, 3) * 64);
        if !shaped || x >= self.width || y >= self.height {
            return None;
        }
        let (tw, th) = ((self.width - x).min(64), (self.height - y).min(64));
        if tag == 4 {
            if self.pending.len() == PENDING_TILES || u32_at(data, 13) as usize != n - 17 {
                return None;
            }
            let (pixels, width, height) = qoi_decode(&data[17..])?;
            let token = u64_at(data, 5);
            if token == 0 || (width, height) != (tw, th) || self.find(token).is_some() {
                return None;
            }
            self.pending.push(ClientTile {
                token,
                width,
                height,
                pixels,
            });
            self.insert(token);
        }
        if tag == 2 {
            self.touch(u64_at(data, 5));
        }
        let mut canvas = self.canvas.take()?;
        let source = match tag {
            2 => Some(
                self.find(u64_at(data, 5))
                    .filter(|tile| (tile.width, tile.height) == (tw, th))?,
            ),
            4 => self.pending.last(),
            _ => None,
        };
        let fill = u32_at(data, 5);
        for yy in 0..th {
            for xx in 0..tw {
                let value = source.map_or(fill, |tile| tile.pixels[(yy * tw + xx) as usize]);
                canvas[((y + yy) * self.width + x + xx) as usize] = value;
            }
        }
        self.canvas = Some(canvas);
        Some(())
    }

    fn element(&mut self, data: &[u8], at: usize) -> Option<()> {
        let tag = data[0];
        if tag == 1 {
            return self.refresh(data, at);
        }
        self.canvas.as_ref()?;
        match tag {
            5 => {
                if data.len() != 9 {
                    return None;
                }
                let [x, y, w, h] = [1, 3, 5, 7].map(|offset| u16_at(data, offset));
                self.video = VideoRect { x, y, w, h };
                rect_valid(self.video, self.width, self.height).then_some(())
            }
            6 => {
                let newer = u32_at(data, 1) == self.serial && self.serial > self.client.serial;
                if data.len() != 5 || !newer {
                    return None;
                }
                self.ended = true;
                Some(())
            }
            7 => self.scroll(data),
            _ => self.tile(data),
        }
    }

    fn apply(&mut self, bytes: &[u8]) -> Option<()> {
        let (size, mut at) = (bytes.len(), 0usize);
        while at < size {
            if size - at < 5 || bytes[at] != 11 {
                return None;
            }
            let n = u32_at(bytes, at + 1) as usize;
            at += 5;
            if n == 0 || n > size - at || self.ended {
                return None;
            }
            let data = &bytes[at..at + n];
            at += n;
            // Short elements are rejected by each tag's exact length check
            // before any field beyond the tag is read.
            let longest_fixed_read = if data[0] == 6 { 5 } else { 9 };
            if n < longest_fixed_read {
                return None;
            }
            self.element(data, at)?;
        }
        self.ended.then_some(())
    }
}

impl TailClient {
    /// A client whose cache keeps `capacity` tiles instead of the viewer's
    /// number, for tests of the eviction order.
    pub(crate) fn with_cache(capacity: usize) -> Self {
        require!(capacity >= 1);
        Self {
            width: 0,
            height: 0,
            serial: 0,
            canvas: None,
            cache: HashMap::new(),
            order: VecDeque::new(),
            capacity,
            video: VideoRect::default(),
        }
    }

    /// Drops every cached tile.
    pub fn evict(&mut self) {
        self.cache.clear();
        self.order.clear();
    }

    /// How many tiles the cache holds.
    pub fn cached(&self) -> usize {
        self.order.len()
    }

    /// Applies one packet atomically; `false` leaves the client unchanged.
    pub fn decode(&mut self, bytes: &[u8], serial: u32) -> bool {
        let mut transaction = Transaction {
            client: self,
            serial,
            width: self.width,
            height: self.height,
            canvas: self.canvas.clone(),
            pending: Vec::new(),
            order: self.order.clone(),
            video: self.video,
            reset: false,
            ended: false,
            scrolled: false,
        };
        if transaction.apply(bytes).is_none() {
            return false;
        }
        let Transaction {
            width,
            height,
            canvas,
            pending,
            order,
            video,
            ..
        } = transaction;
        // The cache is what the packet's last element left of it.
        let kept: HashSet<u64> = order.iter().copied().collect();
        self.cache.retain(|token, _| kept.contains(token));
        for tile in pending {
            if kept.contains(&tile.token) {
                self.cache.insert(tile.token, tile);
            }
        }
        self.order = order;
        (self.width, self.height, self.serial) = (width, height, serial);
        self.canvas = canvas;
        self.video = video;
        true
    }

    /// Requires that the canvas equals fixture `scenario`, fully opaque.
    pub fn check(&self, scenario: u32) {
        let pixels = self.pixels();
        for y in 0..self.height {
            for x in 0..self.width {
                let expected = fixture_color(x, y, self.width, self.height, scenario);
                let value = pixels[(y * self.width + x) as usize];
                let actual = ((value & 255) << 16) | (value & 0xff00) | ((value >> 16) & 255);
                if actual != expected || (value >> 24) != 255 {
                    eprintln!(
                        "tail pixel mismatch scenario={scenario} at {x},{y} got={actual:08x} want={expected:08x}"
                    );
                    require!(false);
                }
            }
        }
    }

    /// Serial of the last accepted packet.
    pub fn serial(&self) -> u32 {
        self.serial
    }

    /// The current canvas (`0xAABBGGRR`), empty before the first refresh.
    pub fn pixels(&self) -> &[u32] {
        self.canvas.as_deref().unwrap_or(&[])
    }

    /// Mutable canvas, for tests that poison decoded-overlay pixels.
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.canvas.as_deref_mut().unwrap_or(&mut [])
    }

    /// The video region announced by the last accepted packet.
    pub fn video(&self) -> VideoRect {
        self.video
    }

    /// Address of the canvas allocation, to prove a rejected packet kept it.
    pub fn canvas_identity(&self) -> Option<*const u32> {
        self.canvas.as_ref().map(|canvas| canvas.as_ptr())
    }
}
