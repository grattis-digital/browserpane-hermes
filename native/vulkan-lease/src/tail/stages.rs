// SPDX-License-Identifier: AGPL-3.0-only
//! The stage timing diagnostic (`--tail-stages`): how long the first one to
//! seven tail stages take for fixed frame pairs at three geometries.
//!
//! A prefix time is a completion latency of an isolated worker with no other
//! GPU client. Differences between prefixes attribute cost to a stage; they
//! are not frame rates and say nothing about a browser sharing the GPU.

use std::io::Write;

use bpane_gpu_clients::lease::LeaseConnection;
use bpane_gpu_clients::painter::RootPainter;

use super::main::{DIMENSIONS, Display, Source};
use super::{Previous, STAGES, Tail};
use crate::pipeline::Pipeline;
use crate::{require, require_some};

const WARMUP: usize = 2;
const ROUNDS: usize = 8;

/// `(name, scenario, compared)`: the fixture painted over the acknowledged
/// base frame and whether it is encoded as a difference or as a refresh.
const CASES: [(&str, u32, bool); 5] = [
    ("unchanged", 0, true),
    ("small", 1, true),
    ("scroll", 4, true),
    ("noise", 6, true),
    ("refresh", 0, false),
];

/// The median of an even number of samples.
fn median(samples: &mut [f64; ROUNDS]) -> f64 {
    samples.sort_by(f64::total_cmp);
    f64::midpoint(samples[ROUNDS / 2 - 1], samples[ROUNDS / 2])
}

/// Runs the diagnostic and prints its JSON document.
pub fn tail_stages_main(pipeline: &Pipeline, validation: bool) -> i32 {
    let mut tail = Tail::open(pipeline);
    let connection = (!pipeline.software).then(LeaseConnection::connect);
    let display = connection.as_ref().map(|connection| {
        let painter = require_some!(RootPainter::create(connection.xcb()));
        Display {
            connection,
            painter,
        }
    });
    let source = Source { pipeline, display };
    let names = STAGES.map(|name| format!("\"{name}\"")).join(",");
    print!(
        "{{\"schema\":1,\"mode\":\"vulkan-gpu-tail-stages\",\"software\":{},\"validation\":{validation},\
         \"warmup\":{WARMUP},\"rounds\":{ROUNDS},\"stages\":[{names}],\"cases\":[",
        pipeline.software
    );
    let mut first = true;
    for (w, h) in DIMENSIONS {
        tail.reset();
        source.resize(w, h);
        let mut base = source.acquire(w, h, 0);
        let packet = tail.encode(pipeline, Previous::None, &mut base.image, (w, h), 0);
        require!(tail.ack(packet.serial));
        for (name, scenario, compared) in CASES {
            let mut current = source.acquire(w, h, scenario);
            let mut prefix = [0.0; STAGES.len()];
            for (index, slot) in prefix.iter_mut().enumerate() {
                let mut samples = [0.0; ROUNDS];
                for round in 0..WARMUP + ROUNDS {
                    let previous = if compared {
                        Previous::Image(&mut base.image)
                    } else {
                        Previous::None
                    };
                    let ms =
                        tail.time_stages(pipeline, previous, &mut current.image, (w, h), index + 1);
                    if let Some(sample) = round.checked_sub(WARMUP) {
                        samples[sample] = ms;
                    }
                }
                *slot = median(&mut samples);
            }
            source.release(&mut current);
            let values = prefix.map(|ms| format!("{ms:.6}")).join(",");
            print!(
                "{}{{\"width\":{w},\"height\":{h},\"name\":\"{name}\",\"scenario\":{scenario},\
                 \"compared\":{compared},\"prefixMs\":[{values}]}}",
                if first { "" } else { "," }
            );
            require!(std::io::stdout().flush().is_ok());
            first = false;
        }
        source.release(&mut base);
    }
    tail.close(pipeline);
    if let Some(display) = source.display {
        display.painter.free();
    }
    drop(connection);
    require!(pipeline.validation_errors() == 0);
    println!("],\"validationErrors\":0}}");
    0
}
