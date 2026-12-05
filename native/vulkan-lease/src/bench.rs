// SPDX-License-Identifier: AGPL-3.0-only
//! The immutable-pair benchmark and audit cases at three geometries.

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::compare::{
    COMPARE_VARIANTS, CompareKernel, compare_close, compare_init, compare_run,
};
use bpane_gpu_clients::gles::{GL_ALREADY_SIGNALED, GL_CONDITION_SATISFIED};
use bpane_gpu_clients::lease::{LeaseConnection, LeaseFrame, LeaseGpu};
use bpane_gpu_clients::lease_wire::STATUS_OK;
use bpane_gpu_clients::painter::RootPainter;
use bpane_gpu_clients::xdisplay::XDisplay;
use bpane_vulkan_lease::audit::{audit_clocks, audit_samples};
use bpane_vulkan_lease::fixture::{fixture_x11, frame_check};
use bpane_vulkan_lease::oracle::{Oracle, result_check};
use bpane_vulkan_lease::pipeline::{FrameImage, Params, Pipeline, thread_now};
use bpane_vulkan_lease::{require, require_some};

use crate::Options;

const WARMUP: u32 = 2;
const ROUNDS: u32 = 8;
const DIMENSIONS: [(u32, u32); 3] = [(1280, 720), (1365, 767), (1920, 1080)];

/// The leased display and the GLES comparison consumer of a hardware run.
struct Hardware<'c> {
    gpu: LeaseGpu,
    kernels: [CompareKernel; COMPARE_VARIANTS],
    connection: &'c LeaseConnection,
    painter: RootPainter<'c>,
}

fn gl_samples(hardware: &Hardware<'_>, leases: &[LeaseFrame; 2], oracle: &Oracle) {
    let gl = hardware.gpu.gl();
    let status = require_some!(gl.wait_commands_complete(2_000_000_000));
    require!(status == GL_ALREADY_SIGNALED || status == GL_CONDITION_SATISFIED);
    print!("\"gles\":[");
    for round in 0..WARMUP + ROUNDS {
        for k in 0..2 {
            let kernel = &hardware.kernels[if (k + round) % 2 != 0 { 5 } else { 0 }];
            let cpu = thread_now();
            let times = compare_run(gl, kernel, &leases[1], &leases[0], &oracle.mask);
            let cpu = thread_now() - cpu;
            if round >= WARMUP {
                print!(
                    "{}{{\"variant\":\"{}\",\"round\":{},\"totalMs\":{:.6},\"cpuMs\":{cpu:.6}}}",
                    if round == WARMUP && k == 0 { "" } else { "," },
                    kernel.name,
                    round - WARMUP,
                    times.total,
                );
            }
        }
    }
    print!("],");
}

fn vk_samples(pipeline: &mut Pipeline, params: Params, oracle: &Oracle) {
    print!("\"samples\":[");
    for round in 0..WARMUP + ROUNDS {
        for k in 0..2 {
            let empty = (round + k) % 2 == 0;
            pipeline.record_pipeline(params, empty); // cached programs; recording is outside timing
            let s = pipeline.pipeline_run();
            result_check(pipeline, params, oracle, empty);
            if round >= WARMUP {
                print!(
                    "{}{{\"variant\":\"{}\",\"round\":{},\"submitMs\":{:.6},\"waitMs\":{:.6},\
                     \"copyMs\":{:.6},\"totalMs\":{:.6},\"cpuMs\":{:.6},\"outputBytes\":{},\"commands\":{},\"rawTiles\":{}}}",
                    if round == WARMUP && k == 0 { "" } else { "," },
                    if empty { "empty" } else { "pipeline" },
                    round - WARMUP,
                    s.submit_ms,
                    s.wait_ms,
                    s.copy_ms,
                    s.total_ms,
                    s.cpu_ms,
                    s.bytes,
                    pipeline.result[0],
                    pipeline.result[1],
                );
            }
        }
    }
    print!("]");
}

fn header(options: Options) {
    let Options {
        software,
        validation,
        inspect_inputs,
        counters,
        ..
    } = options;
    if options.audit {
        print!(
            "{{\"schema\":1,\"mode\":\"vulkan-stack-audit\",\"software\":{software},\"validation\":{validation},\
             \"counters\":{counters},\"warmup\":1,\"rounds\":6,\"intermediateReadbacks\":0,\"timedOutputCopies\":0,"
        );
        audit_clocks();
        print!("\"cases\":[");
    } else {
        print!(
            "{{\"schema\":1,\"mode\":\"vulkan-lease-pipeline\",\"software\":{software},\"validation\":{validation},\"inputOracleFirst\":{inspect_inputs},\
             \"warmup\":{WARMUP},\"rounds\":{ROUNDS},\"intermediateReadbacks\":0,\"cases\":["
        );
    }
}

/// Paints and leases the frame pair of `params`, importing it into both APIs.
fn lease_pair(
    pipeline: &Pipeline,
    hardware: &Hardware<'_>,
    params: Params,
) -> ([LeaseFrame; 2], [FrameImage; 2]) {
    let Params {
        width,
        height,
        scenario,
        ..
    } = params;
    fixture_x11(&hardware.painter, width, height, 0);
    let first = hardware.connection.acquire(STATUS_OK);
    if scenario != 0 {
        fixture_x11(&hardware.painter, width, height, scenario);
    }
    let mut leases = [first, hardware.connection.acquire(STATUS_OK)];
    require!(
        leases
            .iter()
            .all(|lease| (lease.wire.width, lease.wire.height) == (width, height))
            && leases[0].wire.generation == leases[1].wire.generation
    );
    let mut frames = [FrameImage::default(); 2];
    for (frame, lease) in frames.iter_mut().zip(&mut leases) {
        *frame = pipeline.image_import(lease);
        hardware.gpu.import(lease);
    }
    (leases, frames)
}

fn case(
    pipeline: &mut Pipeline,
    hardware: Option<&Hardware<'_>>,
    options: Options,
    params: Params,
    first: bool,
) {
    let Params {
        width,
        height,
        scenario,
        ..
    } = params;
    let oracle = Oracle::build(params);
    let import_start = now_ms();
    let (mut leases, mut frames) = match hardware {
        Some(hardware) => {
            let (leases, frames) = lease_pair(pipeline, hardware, params);
            (Some(leases), frames)
        }
        None => (
            None,
            [
                pipeline.image_owned(width, height),
                pipeline.image_owned(width, height),
            ],
        ),
    };
    let import_ms = now_ms() - import_start;
    let check_frames = |leases: &[LeaseFrame; 2], hardware: &Hardware<'_>| {
        frame_check(hardware.gpu.gl(), &leases[0], 0);
        frame_check(hardware.gpu.gl(), &leases[1], scenario);
    };
    if let (Some(hardware), Some(leases), true) = (hardware, &leases, options.inspect_inputs) {
        check_frames(leases, hardware);
    }
    if !first {
        print!(",");
    }
    print!(
        "{{\"width\":{width},\"height\":{height},\"scenario\":{scenario},\"importMs\":{import_ms:.6},"
    );
    pipeline.images_bind(&frames);
    let prepare = now_ms();
    pipeline.images_prepare(&frames, params);
    let prepare = now_ms() - prepare;
    print!("\"prepareMs\":{prepare:.6},");
    if options.audit {
        audit_samples(pipeline, params, &oracle, options.counters);
    } else {
        vk_samples(pipeline, params, &oracle);
    }
    pipeline.images_release(&frames);
    print!(",");
    if let (Some(hardware), Some(leases)) = (hardware, &leases) {
        // V3D 25 CSD does not consume the EGL native in_fence_fd.
        // Vulkan explicitly waits producer semaphores; run GLES only
        // after Vulkan completes AND returns foreign ownership. No
        // CPU pixel read or fabricated sleep establishes readiness.
        if !options.audit {
            gl_samples(hardware, leases, &oracle);
        }
        // Full CPU image oracles only after the complete timed case.
        check_frames(leases, hardware);
    }
    print!("\"pixelErrors\":0}}");
    for index in 0..2 {
        pipeline.image_destroy(&mut frames[index]);
        if let (Some(hardware), Some(leases)) = (hardware, &mut leases) {
            hardware.gpu.destroy(&mut leases[index]);
            hardware.connection.release(&mut leases[index]);
        }
    }
}

/// Runs every case and prints the JSON document up to its final line.
pub fn run(pipeline: &mut Pipeline, options: Options) {
    let connection;
    let hardware = if options.software {
        None
    } else {
        let gpu = LeaseGpu::open();
        let kernels = compare_init(gpu.gl());
        connection = LeaseConnection::connect();
        let painter = require_some!(RootPainter::create(connection.xcb()));
        Some(Hardware {
            gpu,
            kernels,
            connection: &connection,
            painter,
        })
    };
    header(options);
    for (size, (width, height)) in DIMENSIONS.into_iter().enumerate() {
        if hardware.is_some() && size != 0 {
            require_some!(XDisplay::open()).resize_screen(width, height);
        }
        for scenario in 0..5 {
            let params = Params {
                width,
                height,
                scenario,
                spare: 0,
            };
            case(
                pipeline,
                hardware.as_ref(),
                options,
                params,
                size == 0 && scenario == 0,
            );
        }
    }
    if let Some(hardware) = hardware {
        compare_close(hardware.gpu.gl(), &hardware.kernels);
    }
}
