// SPDX-License-Identifier: AGPL-3.0-only
//! The stage timing diagnostic (`--tail-stages`): for every variant, how long
//! its first one to N stages take for fixed frame pairs at three geometries,
//! and whether the variants emitted the same packet for each pair.
//!
//! A prefix time is a completion latency of an isolated worker with no other
//! GPU client. Differences between prefixes attribute cost to a stage; they
//! are not frame rates and say nothing about a browser sharing the GPU.

use std::io::Write;

use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::painter::RootPainter;

use super::main::{DIMENSIONS, Display, Held, Source};
use super::{Previous, Tail, TailPacket, Variant};
use crate::pipeline::Pipeline;
use crate::{require, require_some};

const WARMUP: usize = 2;
const ROUNDS: usize = 8;

/// `(name, acknowledged, scenario, compared)`: the fixture of the acknowledged
/// frame, the fixture encoded and whether it is encoded as a difference from
/// the acknowledged frame or as a refresh.
const CASES: [(&str, u32, u32, bool); 8] = [
    ("unchanged", 0, 0, true),
    ("small", 0, 1, true),
    ("scroll", 0, 4, true),
    ("noise", 0, 6, true),
    ("refresh", 0, 0, false),
    // Every tile differs from the acknowledged frame and none is uniform:
    // the frame a page that repaints its whole viewport produces.
    ("changed", 0, 11, true),
    // Everything below a static band moved by exactly one tile, up and back.
    ("tile-scroll", 12, 13, true),
    ("tile-scroll-back", 13, 12, true),
];

/// The median of an even number of samples.
fn median(samples: &mut [f64; ROUNDS]) -> f64 {
    samples.sort_by(f64::total_cmp);
    f64::midpoint(samples[ROUNDS / 2 - 1], samples[ROUNDS / 2])
}

/// FNV-1a of a packet: enough to report whether two variants agree.
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// What one variant emitted for a case.
#[derive(Clone, Copy)]
struct Emitted {
    packet: TailPacket,
    digest: u64,
}

/// One tail per variant over the same frames.
struct Bench<'a> {
    pipeline: &'a Pipeline,
    source: Source<'a>,
    tails: Vec<Tail>,
}

impl Bench<'_> {
    /// Acknowledges a frame of `scenario` on every tail.
    fn base(&mut self, (w, h): (u32, u32), scenario: u32) -> Held {
        let mut base = self.source.acquire(w, h, scenario);
        for tail in &mut self.tails {
            tail.reset();
            let packet = tail.encode(self.pipeline, Previous::None, &mut base.image, (w, h), 0);
            require!(tail.ack(packet.serial));
        }
        base
    }

    /// Encodes every case at one geometry with every variant and drops the
    /// packets. The tails have encoded the same number of packets when this
    /// runs, so equal content means equal bytes, serials included.
    fn emitted(&mut self, size: (u32, u32)) -> Vec<Vec<Emitted>> {
        self.source.resize(size.0, size.1);
        let mut cases = Vec::with_capacity(CASES.len());
        for (_, acknowledged, scenario, compared) in CASES {
            let mut base = self.base(size, acknowledged);
            let mut current = self.source.acquire(size.0, size.1, scenario);
            let mut case = Vec::with_capacity(self.tails.len());
            for tail in &mut self.tails {
                let previous = if compared {
                    Previous::Image(&mut base.image)
                } else {
                    Previous::None
                };
                let packet = tail.encode(self.pipeline, previous, &mut current.image, size, 0);
                let digest = digest(tail.packet_bytes(&packet));
                tail.reject(false);
                case.push(Emitted { packet, digest });
            }
            self.source.release(&mut current);
            self.source.release(&mut base);
            cases.push(case);
        }
        cases
    }

    /// The median completion time of each stage prefix of one tail.
    fn prefixes(
        &mut self,
        tail: usize,
        base: &mut Held,
        current: &mut Held,
        (size, compared): ((u32, u32), bool),
    ) -> Vec<f64> {
        let tail = &mut self.tails[tail];
        let mut prefix = Vec::new();
        for stages in 1..=tail.variant().stage_names().count() {
            let mut samples = [0.0; ROUNDS];
            for round in 0..WARMUP + ROUNDS {
                let previous = if compared {
                    Previous::Image(&mut base.image)
                } else {
                    Previous::None
                };
                let ms =
                    tail.time_stages(self.pipeline, previous, &mut current.image, size, stages);
                if let Some(sample) = round.checked_sub(WARMUP) {
                    samples[sample] = ms;
                }
            }
            prefix.push(median(&mut samples));
        }
        prefix
    }

    /// Times every case at one geometry and prints its records.
    fn timed(&mut self, size: (u32, u32), emitted: &[Vec<Emitted>], first: &mut bool) {
        self.source.resize(size.0, size.1);
        for ((name, acknowledged, scenario, compared), emitted) in CASES.into_iter().zip(emitted) {
            let mut base = self.base(size, acknowledged);
            let mut current = self.source.acquire(size.0, size.1, scenario);
            let mut variants = Vec::with_capacity(self.tails.len());
            for (tail, emitted) in emitted.iter().enumerate() {
                let prefix = self.prefixes(tail, &mut base, &mut current, (size, compared));
                let values: Vec<String> = prefix.iter().map(|ms| format!("{ms:.6}")).collect();
                variants.push(format!(
                    "{{\"name\":\"{}\",\"outputBytes\":{},\"outputDigest\":\"{:016x}\",\"prefixMs\":[{}]}}",
                    self.tails[tail].variant().name(),
                    emitted.packet.size,
                    emitted.digest,
                    values.join(",")
                ));
            }
            self.source.release(&mut current);
            self.source.release(&mut base);
            let packet = emitted[0].packet;
            print!(
                "{}{{\"width\":{},\"height\":{},\"name\":\"{name}\",\"acknowledged\":{acknowledged},\"scenario\":{scenario},\
                 \"compared\":{compared},\"skipped\":{},\"fills\":{},\"refs\":{},\"qoi\":{},\"scroll\":{},\
                 \"variants\":[{}]}}",
                if *first { "" } else { "," },
                size.0,
                size.1,
                packet.skipped,
                packet.fills,
                packet.refs,
                packet.qoi,
                packet.scroll,
                variants.join(",")
            );
            require!(std::io::stdout().flush().is_ok());
            *first = false;
        }
    }
}

/// The `variants` array of the report: each name with its stage names.
fn variants_json() -> String {
    let variants: Vec<String> = Variant::ALL
        .into_iter()
        .map(|variant| {
            let stages: Vec<String> = variant
                .stage_names()
                .map(|name| format!("\"{name}\""))
                .collect();
            format!(
                "{{\"name\":\"{}\",\"stages\":[{}]}}",
                variant.name(),
                stages.join(",")
            )
        })
        .collect();
    variants.join(",")
}

/// Runs the diagnostic and prints its JSON document.
pub fn tail_stages_main(pipeline: &Pipeline, validation: bool) -> i32 {
    let connection = (!pipeline.software).then(LeaseConnection::connect);
    let display = connection.as_ref().map(|connection| {
        let painter = require_some!(RootPainter::create(connection.xcb()));
        Display {
            connection,
            painter,
        }
    });
    let mut bench = Bench {
        pipeline,
        source: Source { pipeline, display },
        tails: Variant::ALL
            .into_iter()
            .map(|variant| Tail::open(pipeline, variant, false))
            .collect(),
    };
    // Every geometry is emitted before anything is timed: timing submits a
    // different number of packets per variant, which separates the serials.
    let emitted: Vec<Vec<Vec<Emitted>>> = DIMENSIONS
        .map(|size| bench.emitted(size))
        .into_iter()
        .collect();
    let identical = emitted.iter().flatten().all(|case| {
        case.iter().all(|emitted| {
            (emitted.packet.size, emitted.digest) == (case[0].packet.size, case[0].digest)
        })
    });
    // The software fixture is the gate. Hardware reports a difference instead
    // of stopping, so that its timings are not lost with it.
    require!(identical || !pipeline.software);
    print!(
        "{{\"schema\":2,\"mode\":\"vulkan-gpu-tail-stages\",\"software\":{},\"validation\":{validation},\
         \"warmup\":{WARMUP},\"rounds\":{ROUNDS},\"identicalOutput\":{identical},\"variants\":[{}],\"cases\":[",
        pipeline.software,
        variants_json()
    );
    let mut first = true;
    for (size, emitted) in DIMENSIONS.into_iter().zip(&emitted) {
        bench.timed(size, emitted, &mut first);
    }
    for tail in bench.tails.drain(..) {
        tail.close(pipeline);
    }
    if let Some(display) = bench.source.display {
        display.painter.free();
    }
    drop(connection);
    require!(pipeline.validation_errors() == 0);
    println!("],\"validationErrors\":0}}");
    0
}
