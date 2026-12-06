// SPDX-License-Identifier: AGPL-3.0-only
//! Reports whether the V3D device behind a DRM node has stopped completing
//! jobs. Reads sysfs only: it never opens the device, so it is safe to run
//! against a device that must not receive another client.
//!
//! Exit status 0 with `BPANE_GPU_DEVICE_OK` or
//! `BPANE_GPU_DEVICE_STATS_UNAVAILABLE` (no evidence either way), 3 with
//! `BPANE_GPU_DEVICE_STALLED`, 64 for a usage error.

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use bpane_gpu_clients::gpu_stats::{MAX_STATS_BYTES, QueueSample, parse, stalled_queues};

const EXIT_STALLED: u8 = 3;
const EXIT_USAGE: u8 = 64;
const SAMPLES: u32 = 4;
const DEFAULT_WINDOW_MS: u64 = 3_000;
const WINDOW_MS: std::ops::RangeInclusive<u64> = 2_100..=60_000;

struct Options {
    device: PathBuf,
    window_ms: u64,
}

fn options(mut args: impl Iterator<Item = String>) -> Option<Options> {
    let mut options = Options {
        device: PathBuf::from("/dev/bpane-render"),
        window_ms: DEFAULT_WINDOW_MS,
    };
    while let Some(flag) = args.next() {
        let value = args.next()?;
        match flag.as_str() {
            "--device" => options.device = PathBuf::from(value),
            "--window-ms" => options.window_ms = value.parse().ok()?,
            _ => return None,
        }
    }
    WINDOW_MS.contains(&options.window_ms).then_some(options)
}

/// The statistics attribute of the character device at `device`.
fn stats_path(device: &Path) -> Result<PathBuf, String> {
    let metadata = std::fs::metadata(device).map_err(|error| format!("device:{error}"))?;
    if !metadata.file_type().is_char_device() {
        return Err("device:not a character device".to_owned());
    }
    let (major, minor) = (libc::major(metadata.rdev()), libc::minor(metadata.rdev()));
    Ok(PathBuf::from(format!(
        "/sys/dev/char/{major}:{minor}/device/gpu_stats"
    )))
}

fn read_sample(path: &Path) -> Result<Vec<QueueSample>, String> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| {
            file.take(MAX_STATS_BYTES as u64 + 1)
                .read_to_string(&mut text)
        })
        .map_err(|error| format!("read:{error}"))?;
    parse(&text).map_err(|error| format!("parse:{error}"))
}

fn observe(options: &Options) -> Result<Vec<Vec<QueueSample>>, String> {
    let path = stats_path(&options.device)?;
    let pause = Duration::from_millis(options.window_ms / u64::from(SAMPLES - 1));
    let mut samples = Vec::new();
    for index in 0..SAMPLES {
        if index > 0 {
            std::thread::sleep(pause);
        }
        samples.push(read_sample(&path)?);
    }
    Ok(samples)
}

fn main() -> ExitCode {
    let Some(options) = options(std::env::args().skip(1)) else {
        eprintln!("usage: gpu-stall-check [--device PATH] [--window-ms 2100..60000]");
        return ExitCode::from(EXIT_USAGE);
    };
    let samples = match observe(&options) {
        Ok(samples) => samples,
        Err(reason) => {
            println!("BPANE_GPU_DEVICE_STATS_UNAVAILABLE reason={reason}");
            return ExitCode::SUCCESS;
        }
    };
    let stalled = stalled_queues(&samples);
    if stalled.is_empty() {
        println!("BPANE_GPU_DEVICE_OK window_ms={}", options.window_ms);
        return ExitCode::SUCCESS;
    }
    println!(
        "BPANE_GPU_DEVICE_STALLED queues={} window_ms={}",
        stalled.join(","),
        options.window_ms
    );
    ExitCode::from(EXIT_STALLED)
}
