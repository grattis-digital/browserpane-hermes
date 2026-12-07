// SPDX-License-Identifier: AGPL-3.0-only
//! Software checks of how a video region masks, moves through and leaves
//! the lossless tile stream.

use super::{VideoRect, rect_equal};
use crate::fixture::fixture_color;
use crate::pipeline::{FrameImage, Params, Pipeline};
use crate::require;
use crate::tail::{Previous, Tail, TailClient, TailPacket, Variant};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const REGION: VideoRect = VideoRect {
    x: 130,
    y: 66,
    w: 642,
    h: 362,
};
const NONE: VideoRect = VideoRect {
    x: 0,
    y: 0,
    w: 0,
    h: 0,
};

/// One sender per tail variant and one receiving test peer on a fixture
/// frame pair. Every variant encodes every step and must emit the bytes of
/// the first.
struct Session<'p> {
    pipeline: &'p Pipeline,
    frames: [FrameImage; 2],
    tails: Vec<Tail>,
    client: TailClient,
}

impl<'p> Session<'p> {
    fn open(pipeline: &'p Pipeline, scenario: u32) -> Self {
        let frames = [
            pipeline.image_owned(WIDTH, HEIGHT),
            pipeline.image_owned(WIDTH, HEIGHT),
        ];
        pipeline.images_bind(&frames);
        pipeline.images_prepare(
            &frames,
            Params {
                width: WIDTH,
                height: HEIGHT,
                scenario,
                spare: 0,
            },
        );
        Self {
            pipeline,
            frames,
            tails: Variant::ALL
                .into_iter()
                .map(|variant| Tail::open(pipeline, variant, false))
                .collect(),
            client: TailClient::default(),
        }
    }

    /// Encodes frame `current` against `previous` (`None`: nothing retained).
    fn encode(&mut self, previous: Option<usize>, current: usize) -> TailPacket {
        let [first, second] = &mut self.frames;
        let (mut previous, current) = match (previous, current) {
            (None, 0) => (Previous::None, first),
            (None, _) => (Previous::None, second),
            (Some(0), 1) => (Previous::Image(first), second),
            (Some(_), _) => (Previous::Same, second),
        };
        let mut first: Option<TailPacket> = None;
        for index in 0..self.tails.len() {
            let previous = match &mut previous {
                Previous::None => Previous::None,
                Previous::Same => Previous::Same,
                Previous::Image(image) => Previous::Image(image),
            };
            let size = (WIDTH, HEIGHT);
            let packet = self.tails[index].encode(self.pipeline, previous, current, size, 16);
            let Some(first) = &first else {
                first = Some(packet);
                continue;
            };
            let bytes = self.tails[index].packet_bytes(&packet);
            require!(bytes == self.tails[0].packet_bytes(first));
        }
        first.unwrap_or_default()
    }

    fn video(&mut self, rect: VideoRect) {
        for tail in &mut self.tails {
            tail.video = rect;
        }
    }

    fn ack(&mut self, serial: u32) -> bool {
        self.tails.iter_mut().all(|tail| tail.ack(serial))
    }

    fn reject(&mut self, reset: bool) {
        for tail in &mut self.tails {
            tail.reject(reset);
        }
    }

    fn decode(&mut self, packet: &TailPacket) -> bool {
        self.client
            .decode(self.tails[0].packet_bytes(packet), packet.serial)
    }

    /// Zeroes the receiver's pixels inside `rect`, as a decoded overlay would.
    fn poison(&mut self, rect: VideoRect) {
        let canvas = self.client.pixels_mut();
        for y in rect.y..rect.y + rect.h {
            let row = (y * WIDTH) as usize;
            canvas[row + rect.x as usize..row + (rect.x + rect.w) as usize].fill(0);
        }
    }

    fn close(mut self) {
        for tail in self.tails.drain(..) {
            tail.close(self.pipeline);
        }
        self.pipeline.image_destroy(&mut self.frames[0]);
        self.pipeline.image_destroy(&mut self.frames[1]);
    }
}

fn inside(rect: VideoRect, x: u32, y: u32) -> bool {
    x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h
}

fn boundary_motion(pipeline: &Pipeline) {
    for scenario in 9..=10 {
        let mut s = Session::open(pipeline, scenario);
        s.video(REGION);
        let first = s.encode(None, 0);
        require!(s.decode(&first));
        require!(s.ack(first.serial));
        let motion = s.encode(Some(0), 1);
        // Pure video motion: zero lossless tile commands, even at odd grid edges.
        // A one-pixel change just outside the crop must still repair its cell.
        require!(motion.skipped == if scenario == 9 { 240 } else { 239 });
        require!(s.decode(&motion));
        require!(s.ack(motion.serial));
        for y in 0..HEIGHT {
            for x in (0..WIDTH).filter(|x| !inside(REGION, *x, y)) {
                let changed = scenario == 10 && x == 129 && y == 66;
                let rgb = if changed {
                    0xfedcba
                } else {
                    fixture_color(x, y, WIDTH, HEIGHT, 0)
                };
                let rgba = 0xff00_0000 | (rgb >> 16) | (rgb & 0xff00) | ((rgb & 255) << 16);
                require!(s.client.pixels()[(y * WIDTH + x) as usize] == rgba);
            }
        }
        // ACK image now contains suppressed pixels: they must not inherit
        // older client cache tokens. Repetition and exit must remain exact.
        let again = s.encode(Some(1), 1);
        require!(again.skipped == 240 && s.decode(&again));
        require!(s.ack(again.serial));
        s.video(NONE);
        let leaving = s.encode(Some(1), 1);
        require!(s.decode(&leaving));
        for y in REGION.y..REGION.y + REGION.h {
            for x in REGION.x..REGION.x + REGION.w {
                require!(s.client.pixels()[(y * WIDTH + x) as usize] == 0xffef_cdab);
            }
        }
        require!(s.ack(leaving.serial));
        s.close();
    }
}

fn region_lifecycle(pipeline: &Pipeline, scenario: u32) {
    let mut s = Session::open(pipeline, scenario);
    s.video(REGION);
    let first = s.encode(None, 1);
    require!(s.decode(&first));
    require!(rect_equal(s.client.video(), REGION));
    s.client.check(scenario);
    require!(s.ack(first.serial));
    // Subsequent fully owned tiles skip encoding, including cache metadata.
    let second = s.encode(Some(1), 1);
    // Including unaligned boundary cells: an unchanged region must not force
    // repair/refill every frame merely because it intersects previousVideo.
    require!(second.scroll == 0 && second.skipped == 240);
    require!(s.decode(&second));
    require!(s.ack(second.serial));
    // A decoded overlay is not lossless content. Poison its framebuffer pixels
    // to prove exit repairs happen even when old/current GPU images are equal.
    s.poison(REGION);
    let moved = VideoRect {
        x: 332,
        y: 168,
        w: 642,
        h: 362,
    };
    s.video(moved);
    let moving = s.encode(Some(1), 1);
    require!(moving.scroll == 0 && s.decode(&moving));
    require!(rect_equal(s.client.video(), moved));
    s.client.check(scenario);
    require!(s.ack(moving.serial));
    s.poison(moved);
    s.video(NONE);
    let leaving = s.encode(Some(1), 1);
    require!(leaving.fills + leaving.qoi + leaving.refs > 0 && leaving.scroll == 0);
    require!(s.decode(&leaving));
    require!(s.client.video().w == 0);
    s.client.check(scenario);
    require!(s.ack(leaving.serial));
    // A rejected transition must not commit its exclusion region.
    s.video(REGION);
    let rejected = s.encode(Some(1), 1);
    require!(rejected.serial > leaving.serial);
    s.reject(true);
    s.video(NONE);
    let repair = s.encode(Some(1), 1);
    require!(s.decode(&repair));
    s.client.check(scenario);
    require!(s.ack(repair.serial));
    s.close();
}

/// Runs the video-region tile checks on llvmpipe.
pub fn video_tile_tests(pipeline: &Pipeline) {
    require!(pipeline.software);
    boundary_motion(pipeline);
    for scenario in [2, 7] {
        region_lifecycle(pipeline, scenario);
    }
    eprintln!(
        "GPU video tiles: warm-up, masking, move/exit repair, rejected transition, flat/QOI/cache passed"
    );
}
