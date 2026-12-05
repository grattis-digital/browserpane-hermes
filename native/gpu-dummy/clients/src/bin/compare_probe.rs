// SPDX-License-Identifier: AGPL-3.0-only
//! Hardware-only benchmark of the cached comparison kernels on immutable pairs.

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::compare::{
    COMPARE_VARIANTS, CompareKernel, compare_close, compare_fixture, compare_init, compare_oracle,
    compare_run,
};
use bpane_gpu_clients::gles::{GL_ALREADY_SIGNALED, GL_CONDITION_SATISFIED, Gles};
use bpane_gpu_clients::lease::{LeaseConnection, LeaseFrame, LeaseGpu};
use bpane_gpu_clients::painter::RootPainter;
use bpane_gpu_clients::xdisplay::XDisplay;

/// Intrusive diagnostic boundary only: remove producer/import queue debt
/// before benchmarking repeated reads of the same immutable frame pair.
fn drain(gl: &Gles) -> f64 {
    let start = now_ms();
    let result = gl.wait_commands_complete(2_000_000_000);
    assert!(result.is_some(), "fence");
    assert!(matches!(
        result,
        Some(GL_ALREADY_SIGNALED | GL_CONDITION_SATISFIED)
    ));
    now_ms() - start
}

/// Dirty-tile mask a correct kernel must produce for `scenario`.
fn expected_mask(width: u32, height: u32, scenario: u32) -> [u32; 16] {
    let tiles = width.div_ceil(64) * height.div_ceil(64);
    let mut expected = [0u32; 16];
    match scenario {
        1 => expected[0] = 1,
        2 => (0..tiles).for_each(|tile| expected[(tile / 32) as usize] |= 1 << (tile % 32)),
        3 => expected[((tiles - 1) / 32) as usize] = 1 << ((tiles - 1) % 32),
        _ => {}
    }
    expected
}

fn benchmark(
    gl: &Gles,
    kernels: &[CompareKernel; COMPARE_VARIANTS],
    frames: &[LeaseFrame; 2],
    scenario: u32,
) {
    let (width, height) = (frames[1].wire.width, frames[1].wire.height);
    let expected = expected_mask(width, height, scenario);
    let queue = drain(gl);
    print!(
        "{{\"width\":{width},\"height\":{height},\"scenario\":{scenario},\"producerDrainMs\":{queue:.6},\"samples\":["
    );
    for round in 0..13usize {
        for step in 0..COMPARE_VARIANTS {
            let ordered = if round % 2 == 1 {
                COMPARE_VARIANTS - 1 - step
            } else {
                step
            };
            let kernel = &kernels[(ordered + round + scenario as usize) % COMPARE_VARIANTS];
            let result = compare_run(gl, kernel, &frames[1], &frames[0], &expected);
            if round >= 3 {
                print!(
                    "{}{{\"variant\":\"{}\",\"round\":{},\"setupMs\":{:.6},\"submitMs\":{:.6},\"waitMs\":{:.6},\"totalMs\":{:.6}}}",
                    if round == 3 && step == 0 { "" } else { "," },
                    kernel.name,
                    round - 3,
                    result.setup,
                    result.submit,
                    result.wait,
                    result.total
                );
            }
        }
    }
    print!("],\"maskErrors\":0}}");
}

fn resize(width: u32, height: u32) {
    let display = XDisplay::open();
    assert!(display.is_some(), "display");
    display.expect("checked above").resize_screen(width, height);
}

fn main() {
    bpane_gpu_clients::process::restore_default_sigpipe();
    let gpu = LeaseGpu::open();
    let kernels = compare_init(gpu.gl());
    let connection = LeaseConnection::connect();
    let screen = connection
        .screen()
        .map(|screen| (screen.width_in_pixels(), screen.height_in_pixels()));
    assert!(screen == Some((1280, 720)));
    let painter = RootPainter::create(connection.xcb()).expect("screen checked above");
    print!(
        "{{\"schema\":1,\"mode\":\"immutable-pair-comparison\",\"metadataBytes\":64,\"warmup\":3,\"rounds\":10,\"cases\":["
    );
    for (size, (width, height)) in [(1280, 720), (1365, 767)].into_iter().enumerate() {
        if size != 0 {
            resize(width, height);
        }
        for scenario in 0..4 {
            let mut frames =
                compare_fixture(&gpu, &connection, &painter, (width, height), scenario);
            if size != 0 || scenario != 0 {
                print!(",");
            }
            benchmark(gpu.gl(), &kernels, &frames, scenario);
            // CPU oracles are after the entire case, never between variants.
            compare_oracle(gpu.gl(), &frames[0], 0);
            compare_oracle(gpu.gl(), &frames[1], scenario);
            for frame in &mut frames {
                gpu.destroy(frame);
                connection.release(frame);
            }
        }
    }
    println!("],\"pixelErrors\":0}}");
    drop(connection);
    compare_close(gpu.gl(), &kernels);
}
