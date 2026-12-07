// SPDX-License-Identifier: AGPL-3.0-only
//! The tail evidence run (`--tail`, `--tail-export`): encode, transport,
//! decode and pixel-check a fixed sequence of steps at three geometries.

use std::fs::{File, OpenOptions};
use std::io::Write;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease::{LeaseConnection, LeaseFrame};
use bpane_gpu_clients::lease_wire::STATUS_OK;
use bpane_gpu_clients::painter::RootPainter;
use bpane_gpu_clients::xdisplay::XDisplay;

use super::selftest::export;
use super::{
    Previous, Tail, TailClient, TailPacket, Variant, client_negative, decoder_tests, tail_transport,
};
use crate::fixture::fixture_x11;
use crate::pipeline::{FrameImage, Params, Pipeline};
use crate::{require, require_some};

const WIRE_PATH: &str = "/tmp/bpane-gpu-tail.wire";
pub(super) const DIMENSIONS: [(u32, u32); 3] = [(1280, 720), (1365, 767), (1920, 1080)];

/// What happens to a step's packet: delivered, dropped in transit, decoded
/// after a cache eviction, or sent after a reconnect.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Deliver = 0,
    Drop = 1,
    CacheMiss = 2,
    Reconnect = 3,
}

/// `(scenario, flags, name, action)`.
// Dropped packets retain the ACK image; cache misses reset the sender only.
// The receiver retains its last complete canvas until the next full refresh.
const STEPS: [(u32, u32, &str, Action); 24] = [
    (0, 0, "cold", Action::Deliver),
    (0, 0, "unchanged", Action::Deliver),
    (5, 0, "tile-copy", Action::Deliver),
    (0, 0, "restore", Action::Deliver),
    (4, 0, "scroll", Action::Deliver),
    (4, 0, "scroll-unchanged", Action::Deliver),
    (6, 0, "noise", Action::Deliver),
    (7, 0, "gradient", Action::Deliver),
    (0, 4, "collision-restore", Action::Deliver),
    (3, 4, "collision-last-pixel", Action::Deliver),
    (1, 0, "dropped", Action::Drop),
    (1, 0, "after-drop", Action::Deliver),
    (0, 0, "before-eviction", Action::Deliver),
    (5, 0, "cache-miss", Action::CacheMiss),
    (5, 0, "cache-recovery", Action::Deliver),
    (0, 8, "motion-disabled", Action::Deliver),
    (2, 0, "solid", Action::Deliver),
    (2, 0, "solid-unchanged", Action::Deliver),
    (8, 0, "solid-last-pixel", Action::Deliver),
    (2, 0, "solid-repair", Action::Deliver),
    (0, 0, "reconnect", Action::Reconnect),
    (12, 0, "banded", Action::Deliver),
    (13, 0, "tile-scroll", Action::Deliver),
    (12, 0, "tile-scroll-back", Action::Deliver),
];

/// The leased display, on hardware runs.
pub(super) struct Display<'c> {
    pub(super) connection: &'c LeaseConnection,
    pub(super) painter: RootPainter<'c>,
}

/// One retained frame: its image and, on hardware, the lease behind it.
#[derive(Default)]
pub(super) struct Held {
    pub(super) image: FrameImage,
    lease: Option<LeaseFrame>,
}

pub(super) struct Source<'a> {
    pub(super) pipeline: &'a Pipeline,
    pub(super) display: Option<Display<'a>>,
}

impl Source<'_> {
    pub(super) fn acquire(&self, w: u32, h: u32, scenario: u32) -> Held {
        let Some(display) = &self.display else {
            // Never overwrite the retained acknowledged image during fixture setup.
            let mut pair = [
                self.pipeline.image_owned(w, h),
                self.pipeline.image_owned(w, h),
            ];
            self.pipeline.images_bind(&pair);
            self.pipeline.images_prepare(
                &pair,
                Params {
                    width: w,
                    height: h,
                    scenario,
                    spare: 0,
                },
            );
            self.pipeline.image_destroy(&mut pair[0]);
            return Held {
                image: pair[1],
                lease: None,
            };
        };
        fixture_x11(&display.painter, w, h, 0);
        if scenario != 0 {
            fixture_x11(&display.painter, w, h, scenario);
        }
        let lease = display.connection.acquire(STATUS_OK);
        require!(lease.wire.width == w && lease.wire.height == h);
        Held {
            image: self.pipeline.image_import(&lease),
            lease: Some(lease),
        }
    }

    pub(super) fn release(&self, frame: &mut Held) {
        if !frame.image.is_held() {
            return;
        }
        self.pipeline.image_destroy(&mut frame.image);
        if let (Some(display), Some(mut lease)) = (&self.display, frame.lease.take()) {
            display.connection.release(&mut lease);
        }
    }

    pub(super) fn resize(&self, w: u32, h: u32) {
        if self.display.is_none() {
            return;
        }
        require_some!(XDisplay::open()).resize_screen(w, h);
    }
}

/// Step-specific expectations on the packet header.
fn step_checks(step: usize, action: Action, packet: &TailPacket, tiles: u32) {
    if matches!(step, 1 | 5 | 17) {
        require!(packet.size == 10 && packet.skipped == tiles);
    }
    if step == 2 {
        require!(packet.refs >= 1);
    }
    if step == 16 {
        require!(packet.fills == tiles && packet.qoi == 0);
    }
    if step == 18 {
        require!(packet.qoi == 1 && packet.fills == 0 && packet.refs == 0);
    }
    if step == 19 {
        require!(packet.fills == 1 && packet.qoi == 0 && packet.size == 24);
    }
    // Repetitive textures can have several equivalent displacements.
    // Require useful reuse AND the complete pixel oracle, not a guessed
    // physical scroll offset. Uncovered/fixed/dynamic pixels are repaired.
    if step == 4 {
        require!(packet.scroll != 0 && packet.skipped > packet.qoi);
    }
    // Unrepeated content moved by exactly one tile under a static band has
    // one displacement, and the vote must not lose it to the exposed rows.
    if step == 22 || step == 23 {
        let dy = if step == 22 { 64 } else { -64 };
        require!(packet.scroll == dy && packet.skipped > packet.qoi + packet.refs);
    }
    if step == 14 || action == Action::Reconnect {
        require!(packet.skipped == 0 && packet.refs == 0 && packet.scroll == 0);
    }
}

#[derive(Default)]
struct Run {
    old: Held,
    client: TailClient,
    wire: Option<File>,
    last_scenario: u32,
    accepted: u32,
    dropped: u32,
    recovered: u32,
}

/// Wall-clock milliseconds of one step outside the encoder.
#[derive(Clone, Copy, Default)]
struct StepTimes {
    prepare: f64,
    transport: f64,
    decode: f64,
}

fn print_step((w, h): (u32, u32), step: usize, packet: &TailPacket, times: StepTimes) {
    let (scenario, flags, name, action) = STEPS[step];
    let StepTimes {
        prepare,
        transport,
        decode,
    } = times;
    print!(
        "{{\"width\":{w},\"height\":{h},\"name\":\"{name}\",\"scenario\":{scenario},\"serial\":{},\
         \"flags\":{flags},\"action\":{},\"outputBytes\":{},\"skipped\":{},\"fills\":{},\"refs\":{},\"qoi\":{},\
         \"scroll\":{},\"prepareMs\":{prepare:.6},\"recordMs\":{:.6},\"completionMs\":{:.6},\"cpuMs\":{:.6},\
         \"transportMs\":{transport:.6},\"decodeMs\":{decode:.6},\"pixelErrors\":0}}",
        packet.serial,
        action as u32,
        packet.size,
        packet.skipped,
        packet.fills,
        packet.refs,
        packet.qoi,
        packet.scroll,
        packet.record_ms,
        packet.completion_ms,
        packet.cpu_ms,
    );
    require!(std::io::stdout().flush().is_ok());
}

impl Run {
    /// Transports and decodes a packet, then accepts it or, after a cache
    /// eviction, requires the miss and resets the sender.
    fn deliver(
        &mut self,
        source: &Source<'_>,
        tail: &mut Tail,
        mut current: Held,
        packet: &TailPacket,
        step: usize,
    ) -> (f64, f64) {
        let (scenario, _, _, action) = STEPS[step];
        let (mut received, transport) = tail_transport(tail.packet_bytes(packet));
        if step == 0 {
            client_negative(&mut self.client, &mut received, packet.serial);
        }
        let start = now_ms();
        let success = self.client.decode(&received, packet.serial);
        let decode = now_ms() - start;
        drop(received);
        if action == Action::CacheMiss {
            require!(packet.refs != 0 && !success);
            tail.reject(true);
            source.release(&mut current);
            self.recovered += 1;
            self.client.check(self.last_scenario);
        } else {
            require!(success);
            self.client.check(scenario);
            export(
                self.wire.as_mut(),
                packet,
                tail.packet_bytes(packet),
                scenario,
            );
            require!(tail.ack(packet.serial) && !tail.ack(packet.serial));
            source.release(&mut self.old);
            self.old = current;
            self.last_scenario = scenario;
            self.accepted += 1;
        }
        (transport, decode)
    }

    /// Runs one step and prints its JSON record.
    fn step(
        &mut self,
        source: &Source<'_>,
        tail: &mut Tail,
        (w, h): (u32, u32),
        (geometry, step): (usize, usize),
    ) {
        let (scenario, flags, _, action) = STEPS[step];
        if action == Action::CacheMiss {
            self.client.evict();
        }
        if action == Action::Reconnect {
            tail.reset();
            source.release(&mut self.old);
        }
        let mut times = StepTimes::default();
        let prepare = now_ms();
        let mut current = source.acquire(w, h, scenario);
        times.prepare = now_ms() - prepare;
        let previous = if self.old.image.is_held() {
            Previous::Image(&mut self.old.image)
        } else {
            Previous::None
        };
        let packet = tail.encode(source.pipeline, previous, &mut current.image, (w, h), flags);
        require!(!tail.ack(packet.serial.wrapping_sub(1)) && tail.pending());
        // These steps use no video region, so a packet changes nothing exactly
        // when the GPU emitted the ten-byte end marker and nothing else.
        require!(tail.unchanged(&packet) == (packet.size == 10));
        if action == Action::Drop {
            tail.reject(false);
            source.release(&mut current);
            self.dropped += 1;
            self.client.check(self.last_scenario);
        } else {
            (times.transport, times.decode) = self.deliver(source, tail, current, &packet, step);
        }
        step_checks(step, action, &packet, w.div_ceil(64) * h.div_ceil(64));
        if geometry != 0 || step != 0 {
            print!(",");
        }
        print_step((w, h), step, &packet, times);
    }
}

/// Runs the whole evidence sequence with the stages of `variant` and prints
/// its JSON document.
pub fn tail_main(
    pipeline: &Pipeline,
    validation: bool,
    export_wire: bool,
    variant: Variant,
) -> i32 {
    decoder_tests();
    let wire = export_wire.then(|| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(WIRE_PATH)
    });
    require!(!export_wire || wire.as_ref().is_some_and(Result::is_ok));
    let mut tail = Tail::open(pipeline, variant, false);
    let connection = (!pipeline.software).then(LeaseConnection::connect);
    let display = connection.as_ref().map(|connection| {
        let painter = require_some!(RootPainter::create(connection.xcb()));
        Display {
            connection,
            painter,
        }
    });
    let source = Source { pipeline, display };
    let mut run = Run {
        wire: wire.and_then(Result::ok),
        ..Run::default()
    };
    print!(
        "{{\"schema\":1,\"mode\":\"vulkan-gpu-tail\",\"software\":{},\"validation\":{validation},\
         \"variant\":\"{}\",\"intermediateReadbacks\":0,\"senderRawPixelCopies\":0,\"steps\":[",
        pipeline.software,
        variant.name()
    );
    for (geometry, (w, h)) in DIMENSIONS.into_iter().enumerate() {
        run.last_scenario = 0;
        source.release(&mut run.old);
        tail.reset();
        source.resize(w, h);
        for step in 0..STEPS.len() {
            run.step(&source, &mut tail, (w, h), (geometry, step));
        }
    }
    source.release(&mut run.old);
    tail.close(pipeline);
    drop(run.client);
    drop(run.wire.take());
    if let Some(display) = source.display {
        display.painter.free();
    }
    drop(connection);
    require!(pipeline.validation_errors() == 0);
    println!(
        "],\"accepted\":{},\"dropped\":{},\"cacheMisses\":{},\"validationErrors\":0,\"pixelErrors\":0}}",
        run.accepted, run.dropped, run.recovered
    );
    0
}
