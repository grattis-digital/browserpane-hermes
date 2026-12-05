// SPDX-License-Identifier: AGPL-3.0-only
//! Stack audit: per-stage, per-submission-mode cost of the compute pipeline.

mod commands;
mod counters;

use std::hint::black_box;

use bpane_gpu_clients::clock::now_ms;

use crate::oracle::Oracle;
use crate::pipeline::{Params, Pipeline, process_now, thread_now};
use crate::{require, vk_ok};
use counters::AuditCounters;

/// Pipeline prefix measured by one sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Empty,
    Bare,
    Classify,
    Compact,
    Full,
}

const STAGES: [(Stage, &str); 5] = [
    (Stage::Empty, "empty"),
    (Stage::Bare, "bare"),
    (Stage::Classify, "classify"),
    (Stage::Compact, "compact"),
    (Stage::Full, "full"),
];
/// Submission modes: `(name, submits, repeats per submit)`.
const MODES: [(&str, u32, u32); 3] = [
    ("single", 1, 1),
    ("serial8", REPEAT, 1),
    ("batch8", 1, REPEAT),
];
pub const REPEAT: u32 = 8;
const WARMUP: u32 = 1;
const ROUNDS: u32 = 6;

/// A named millisecond clock.
type Clock = (&'static str, fn() -> f64);

/// Prints the mean cost of one read of each clock used by the audit.
pub fn audit_clocks() {
    let clocks: [Clock; 3] = [
        ("monotonic", now_ms),
        ("threadCpu", thread_now),
        ("processCpu", process_now),
    ];
    const COUNT: u32 = 10_000;
    print!("\"clockReadMeanNs\":{{");
    for (index, (name, clock)) in clocks.iter().enumerate() {
        let mut sink = 0.0;
        let start = now_ms();
        for _ in 0..COUNT {
            sink += black_box(clock());
        }
        black_box(sink);
        let mean = (now_ms() - start) * 1_000_000.0 / f64::from(COUNT);
        print!("{}\"{name}\":{mean:.3}", if index == 0 { "" } else { "," });
    }
    print!("}},");
}

fn usage() -> libc::rusage {
    // SAFETY: an all-zero `rusage` is a valid value for getrusage to overwrite.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `usage` is a live, writable `rusage`.
    require!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0);
    usage
}

fn usage_ms(time: libc::timeval) -> f64 {
    time.tv_sec as f64 * 1000.0 + time.tv_usec as f64 / 1000.0
}

fn sample(
    pipeline: &mut Pipeline,
    params: Params,
    oracle: &Oracle,
    (stage, mode, round): (usize, usize, u32),
    counters: bool,
) {
    let (stage, stage_name) = STAGES[stage];
    let (mode_name, submits, repeats) = MODES[mode];
    pipeline.audit_record(params, stage, repeats);
    let before_usage = usage();
    let before = counters.then(AuditCounters::read);
    let (cpu, process, start) = (thread_now(), process_now(), now_ms());
    // No clock reads, result copies, oracle checks, logging or allocations in
    // the serial loop. Only API submission/reset/wait remains on the CPU.
    for _ in 0..submits {
        pipeline.submit(&[]);
        vk_ok!(pipeline.wait());
    }
    let elapsed = now_ms() - start;
    let (process, cpu) = (process_now() - process, thread_now() - cpu);
    let after = counters.then(AuditCounters::read);
    let after_usage = usage();
    if round >= WARMUP {
        print!(
            "{{\"stage\":\"{stage_name}\",\"mode\":\"{mode_name}\",\"round\":{},\"operations\":{},\"waits\":{submits},\
             \"wallMs\":{elapsed:.6},\"threadCpuMs\":{cpu:.6},\"processCpuMs\":{process:.6},\
             \"userCpuMs\":{:.6},\"systemCpuMs\":{:.6},\"voluntarySwitches\":{},\"involuntarySwitches\":{}",
            round - WARMUP,
            submits * repeats,
            usage_ms(after_usage.ru_utime) - usage_ms(before_usage.ru_utime),
            usage_ms(after_usage.ru_stime) - usage_ms(before_usage.ru_stime),
            after_usage.ru_nvcsw - before_usage.ru_nvcsw,
            after_usage.ru_nivcsw - before_usage.ru_nivcsw,
        );
        if let (Some(before), Some(after)) = (&before, &after) {
            counters::print_delta(before, after);
        }
        print!("}}");
    }
    // Validate every stage/mode, including all pixels in a gathered raw tile.
    // This readback is after all clocks/counters; next sample re-records commands.
    pipeline.audit_check(params, oracle, stage);
}

/// Runs and prints every stage/mode sample for one frame pair.
pub fn audit_samples(pipeline: &mut Pipeline, params: Params, oracle: &Oracle, counters: bool) {
    print!("\"samples\":[");
    let mut first = true;
    for round in 0..WARMUP + ROUNDS {
        // Rotate modes and stages so they do not have a fixed temperature/cache
        // ordering. All runs use the same immutable GPU-resident input pair.
        for s in 0..STAGES.len() {
            for m in 0..MODES.len() {
                let stage = (s + round as usize) % STAGES.len();
                let mode = (m + round as usize) % MODES.len();
                if round >= WARMUP {
                    if !first {
                        print!(",");
                    }
                    first = false;
                }
                sample(pipeline, params, oracle, (stage, mode, round), counters);
            }
        }
    }
    print!("]");
}
