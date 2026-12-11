// SPDX-License-Identifier: AGPL-3.0-only
//! `vulkan-probe`: pipeline benchmark, stack audit, tail evidence, live
//! listener/worker, health check and the opt-in hardware video probe.

mod bench;

use bpane_gpu_clients::process::restore_default_sigpipe;
use bpane_vulkan_lease::live::watch::{HEALTH_PATH, health_check};
use bpane_vulkan_lease::live::{live_listen, live_main};
use bpane_vulkan_lease::pipeline::Pipeline;
use bpane_vulkan_lease::require;
use bpane_vulkan_lease::tail::{
    Variant, tail_history_main, tail_main, tail_stages_main, tail_window_main,
};
use bpane_vulkan_lease::video::{video_gpu_test, video_probe, video_tile_tests};

/// Flags of the benchmark, audit and tail modes.
#[derive(Clone, Copy, Debug, Default)]
struct Options {
    software: bool,
    validation: bool,
    inspect_inputs: bool,
    audit: bool,
    counters: bool,
    tail: bool,
    export_wire: bool,
    tail_stages: bool,
    tail_window: bool,
    tail_history: bool,
    variant: Variant,
}

fn env_is_one(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| value == "1")
}

/// Parses the mode flags; `Err` carries the first unknown argument.
fn parse(arguments: &[String]) -> Result<Options, &str> {
    let mut options = Options::default();
    for argument in arguments {
        match argument.as_str() {
            "--software" => options.software = true,
            "--validate" => options.validation = true,
            "--inspect-inputs" => options.inspect_inputs = true,
            "--audit" => options.audit = true,
            "--tail" => options.tail = true,
            "--tail-export" => (options.tail, options.export_wire) = (true, true),
            "--tail-stages" => options.tail_stages = true,
            "--tail-window" => options.tail_window = true,
            "--tail-history" => options.tail_history = true,
            "--audit-counters" => (options.audit, options.counters) = (true, true),
            other => match other.strip_prefix("--tail-variant=").map(Variant::parse) {
                Some(Some(variant)) => options.variant = variant,
                _ => return Err(other),
            },
        }
    }
    Ok(options)
}

/// The single-argument service modes; `None` if `argument` is not one.
fn service(argument: &str) -> Option<i32> {
    match argument {
        "--health" => Some(health_check(HEALTH_PATH)),
        "--video-probe" => {
            require!(env_is_one("BPANE_GPU_VIDEO_TEST"));
            let pipeline = Pipeline::open(false, true);
            let result = video_probe(&pipeline);
            pipeline.close();
            Some(result)
        }
        "--listen" => {
            require!(env_is_one("BPANE_GPU_TAIL"));
            Some(live_listen())
        }
        "--serve" => {
            require!(env_is_one("BPANE_GPU_TAIL"));
            let mut pipeline = Pipeline::open(false, false);
            let result = live_main(&mut pipeline, None);
            pipeline.close();
            Some(result)
        }
        _ => None,
    }
}

fn run() -> i32 {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    if let [argument] = arguments.as_slice() {
        if let Some(result) = service(argument) {
            return result;
        }
    }
    let options = match parse(&arguments) {
        Ok(options) => options,
        Err(unknown) => {
            eprintln!("Unknown argument: {unknown}");
            return 2;
        }
    };
    require!(!(options.audit && options.inspect_inputs));
    require!(!(options.counters && options.software));
    require!(!(options.tail && (options.audit || options.inspect_inputs)));
    let other = options.tail || options.audit || options.inspect_inputs;
    require!(!(options.tail_stages && other));
    require!(!(options.tail_window && (other || options.tail_stages)));
    let others = other || options.tail_stages || options.tail_window;
    require!(!(options.tail_history && others));
    // The variant selects the stages of the evidence runs only; the stage
    // diagnostic times every variant.
    let selects = options.tail || options.tail_window || options.tail_history;
    require!(selects || options.variant == Variant::default());
    require!(options.software || env_is_one("BPANE_GPU_VULKAN_PILOT"));
    let mut pipeline = Pipeline::open(options.software, options.validation);
    if options.software {
        video_gpu_test(&pipeline);
        video_tile_tests(&pipeline);
    }
    if options.tail_stages {
        let result = tail_stages_main(&pipeline, options.validation);
        pipeline.close();
        return result;
    }
    if options.tail_window {
        let result = tail_window_main(&pipeline, options.validation, options.variant);
        pipeline.close();
        return result;
    }
    if options.tail_history {
        let result = tail_history_main(&pipeline, options.validation, options.variant);
        pipeline.close();
        return result;
    }
    if options.tail {
        let result = tail_main(
            &pipeline,
            options.validation,
            options.export_wire,
            options.variant,
        );
        pipeline.close();
        return result;
    }
    bench::run(&mut pipeline, options);
    pipeline.close();
    println!("],\"validationErrors\":0,\"pixelErrors\":0}}");
    0
}

fn main() {
    restore_default_sigpipe();
    std::process::exit(run());
}
