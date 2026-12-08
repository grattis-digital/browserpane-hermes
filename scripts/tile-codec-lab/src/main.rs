// SPDX-License-Identifier: AGPL-3.0-only
//! Offline study of what tile encodings cost on real screenshots. Not part
//! of any image or test gate; see README.md.
//!
//! `tile-codec-lab full <png>...` prints one JSON object per screenshot,
//! `tile-codec-lab delta <before.png> <after.png> <name>` one for a pair,
//! `tile-codec-lab dump <png> <dir>` writes the CPU and GPU QOI batches
//! and an LZ4 block of each, for `decode-cost.ts`.
//! `tile-codec-lab groups <dir> <png>...` prints one JSON object per
//! screenshot for the host's tile group settings and writes each grouped
//! batch to `<dir>` (`-` for none), for `group-cost.ts`.

mod delta;
mod entropy;
mod frame;
mod full;
mod gpuqoi;
mod groups;
mod palette;
mod report;
mod wire;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("full") => {
            for path in &args[1..] {
                let mut report = report::Report::default();
                let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".png");
                full::study(name, &frame::load_png(path), &mut report);
                println!("{}", report.json());
            }
        }
        Some("dump") if args.len() == 3 => {
            let name = args[1].rsplit('/').next().unwrap_or(&args[1]).trim_end_matches(".png");
            let (cpu, gpu) = full::streams(&frame::load_png(&args[1]));
            for (kind, stream) in [("cpu", cpu), ("gpu", gpu)] {
                let lz4 = entropy::Codec::Lz4.compress(&stream);
                std::fs::write(format!("{}/{name}.{kind}.lz4", args[2]), lz4).expect("write");
                std::fs::write(format!("{}/{name}.{kind}.bin", args[2]), stream).expect("write");
            }
        }
        Some("groups") if args.len() >= 3 => {
            let dir = (args[1] != "-").then_some(args[1].as_str());
            for path in &args[2..] {
                let mut report = report::Report::default();
                let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".png");
                groups::study(name, &frame::load_png(path), dir, &mut report);
                println!("{}", report.json());
            }
        }
        Some("delta") if args.len() == 4 => {
            let mut report = report::Report::default();
            delta::study(&args[3], &frame::load_png(&args[1]), &frame::load_png(&args[2]), &mut report);
            println!("{}", report.json());
        }
        _ => {
            eprintln!(
                "usage: tile-codec-lab full <png>... | delta <before> <after> <name> | dump <png> <dir> | groups <dir|-> <png>..."
            );
            std::process::exit(64);
        }
    }
}
