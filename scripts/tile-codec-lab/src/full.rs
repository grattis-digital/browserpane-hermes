// SPDX-License-Identifier: AGPL-3.0-only
//! A whole screenshot shown at once: every tile is new to the viewer, as on
//! a page show or a full refresh. Every stream is built as framed batch
//! bytes and checked to decode to the screenshot's pixels.

use std::collections::HashMap;

use crate::entropy::Codec;
use crate::frame::{Frame, Tile};
use crate::report::{Report, median_ns};
use crate::{gpuqoi, palette, wire};

/// The tile encoders a stream is built from, in order of preference.
#[derive(Clone, Copy, PartialEq)]
enum Image {
    CpuQoi,
    GpuQoi,
    ZstdRaw,
    Paeth,
}

struct Plan {
    name: &'static str,
    image: Image,
    palette: usize,
    dedup: bool,
}

const PLANS: [Plan; 9] = [
    Plan { name: "cpu-qoi", image: Image::CpuQoi, palette: 0, dedup: false },
    Plan { name: "gpu-qoi", image: Image::GpuQoi, palette: 0, dedup: false },
    Plan { name: "zstd1-tile", image: Image::ZstdRaw, palette: 0, dedup: false },
    Plan { name: "paeth", image: Image::Paeth, palette: 0, dedup: false },
    Plan { name: "cpu-pal4", image: Image::CpuQoi, palette: 4, dedup: false },
    Plan { name: "cpu-pal16", image: Image::CpuQoi, palette: 16, dedup: false },
    Plan { name: "gpu-pal16", image: Image::GpuQoi, palette: 16, dedup: false },
    Plan { name: "gpu-dedup", image: Image::GpuQoi, palette: 0, dedup: true },
    Plan { name: "gpu-pal16-dedup", image: Image::GpuQoi, palette: 16, dedup: true },
];

pub fn study(name: &str, frame: &Frame, report: &mut Report) {
    let tiles = frame.tiles(64);
    report.text("name", name);
    report.int("width", frame.width);
    report.int("height", frame.height);
    census(&tiles, report);
    for plan in &PLANS {
        let stream = build(&tiles, plan, report);
        report.int(&format!("{}.bytes", plan.name), stream.len());
        if matches!(plan.name, "cpu-qoi" | "gpu-qoi" | "zstd1-tile" | "cpu-pal16" | "gpu-pal16" | "gpu-pal16-dedup" | "paeth") {
            entropy(plan.name, &stream, report);
        }
    }
    for size in [128, 256] {
        let large = frame.tiles(size);
        let stream = build(&large, &PLANS[0], &mut Report::default());
        report.int(&format!("cpu-qoi-{size}.bytes"), stream.len());
    }
}

/// The framed batches of the CPU host's and the GPU worker's QOI for a
/// whole frame, for the viewer-side decode measurement (`decode-cost.ts`).
pub fn streams(frame: &Frame) -> (Vec<u8>, Vec<u8>) {
    let tiles = frame.tiles(64);
    let mut scratch = Report::default();
    (build(&tiles, &PLANS[0], &mut scratch), build(&tiles, &PLANS[1], &mut scratch))
}

/// Tile counts by colour count, and the QOI bytes of photo-like tiles.
fn census(tiles: &[Tile], report: &mut Report) {
    let mut buckets = [0usize; 6];
    let (mut photo, mut photo_cpu, mut photo_gpu, mut other_cpu, mut other_gpu) = (0, 0, 0, 0, 0);
    for tile in tiles {
        let colours = tile.colours(256).len();
        let bucket = match colours {
            1 => 0,
            2 => 1,
            3..=4 => 2,
            5..=16 => 3,
            17..=256 => 4,
            _ => 5,
        };
        buckets[bucket] += 1;
        if colours == 1 {
            continue;
        }
        let cpu = 22 + qoi::encode_to_vec(&tile.rgba, tile.width as u32, tile.height as u32).unwrap().len();
        let gpu = 22 + gpuqoi::encode(tile).len();
        if tile.photo_like() {
            photo += 1;
            photo_cpu += cpu;
            photo_gpu += gpu;
        } else {
            other_cpu += cpu;
            other_gpu += gpu;
        }
    }
    for (bucket, count) in ["flat", "c2", "c4", "c16", "c256", "many"].iter().zip(buckets) {
        report.int(&format!("tiles.{bucket}"), count);
    }
    report.int("tiles.photo", photo);
    report.int("photo.cpu-qoi", photo_cpu);
    report.int("photo.gpu-qoi", photo_gpu);
    report.int("other.cpu-qoi", other_cpu);
    report.int("other.gpu-qoi", other_gpu);
}

/// Encodes the batch, times the tile encoder over all tiles and checks that
/// every image command decodes to its tile.
fn build(tiles: &[Tile], plan: &Plan, report: &mut Report) -> Vec<u8> {
    let mut stream = Vec::new();
    let mut seen: HashMap<Vec<u8>, u64> = HashMap::new();
    let mut duplicates = 0;
    for (index, tile) in tiles.iter().enumerate() {
        if tile.flat() {
            wire::fill(&mut stream, index, tile.rgba[..4].try_into().unwrap());
            continue;
        }
        let key = wire::key(&tile.rgba);
        if plan.dedup {
            if let Some(&earlier) = seen.get(&tile.rgba) {
                wire::cache_hit(&mut stream, index, earlier);
                duplicates += 1;
                continue;
            }
            seen.insert(tile.rgba.clone(), key);
        }
        let (tag, data) = encode_tile(tile, plan);
        verify(tile, tag, &data);
        wire::image(&mut stream, tag, index, key, &data);
    }
    wire::batch_end(&mut stream);
    report.int(&format!("{}.duplicates", plan.name), duplicates);
    let ns = median_ns(|| {
        for tile in tiles.iter().filter(|tile| !tile.flat()) {
            std::hint::black_box(encode_tile(tile, plan));
        }
    });
    report.int(&format!("{}.encode_us", plan.name), (ns / 1000) as usize);
    stream
}

fn encode_tile(tile: &Tile, plan: &Plan) -> (u8, Vec<u8>) {
    if plan.palette > 0 && tile.colours(plan.palette).len() <= plan.palette {
        return (0x0F, palette::encode(tile).unwrap());
    }
    match plan.image {
        Image::CpuQoi => (0x04, qoi::encode_to_vec(&tile.rgba, tile.width as u32, tile.height as u32).unwrap()),
        Image::GpuQoi => (0x04, gpuqoi::encode(tile)),
        Image::ZstdRaw => (0x0C, zstd_tile(&tile.rgba)),
        Image::Paeth => (0x10, paeth(tile)),
    }
}

/// The CPU host's `BPANE_TILE_CODEC=zstd` (`TileZstdEncoder`): raw RGBA at
/// level 1 through one reused context.
fn zstd_tile(rgba: &[u8]) -> Vec<u8> {
    thread_local! {
        static CONTEXT: std::cell::RefCell<zstd::bulk::Compressor<'static>> =
            std::cell::RefCell::new(zstd::bulk::Compressor::new(1).expect("zstd context"));
    }
    CONTEXT.with(|context| context.borrow_mut().compress(rgba).expect("zstd"))
}

/// PNG's Paeth predictor on the RGB bytes: the residuals an entropy stage
/// over the batch would see from a PNG-like encoder.
fn paeth(tile: &Tile) -> Vec<u8> {
    let (w, h) = (tile.width, tile.height);
    let at = |x: usize, y: usize, c: usize| i16::from(tile.rgba[(y * w + x) * 4 + c]);
    let mut out = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let a = if x > 0 { at(x - 1, y, c) } else { 0 };
                let b = if y > 0 { at(x, y - 1, c) } else { 0 };
                let d = if x > 0 && y > 0 { at(x - 1, y - 1, c) } else { 0 };
                let p = a + b - d;
                let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - d).abs());
                let predicted = if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { d };
                out.push((at(x, y, c) - predicted) as u8);
            }
        }
    }
    out
}

fn verify(tile: &Tile, tag: u8, data: &[u8]) {
    let decoded = match tag {
        0x04 => qoi::decode_to_vec(data).expect("qoi decodes").1,
        0x0F => palette::decode(data, tile.width, tile.height).expect("palette decodes"),
        0x0C => zstd::bulk::decompress(data, tile.pixels() * 4).expect("zstd decodes"),
        _ => return,
    };
    let opaque: Vec<u8> = decoded
        .chunks_exact(if decoded.len() == tile.pixels() * 3 { 3 } else { 4 })
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    assert!(opaque == tile.rgba, "round trip of a tile differs");
}

fn entropy(name: &str, stream: &[u8], report: &mut Report) {
    for codec in Codec::ALL {
        let packed = codec.compress(stream);
        assert_eq!(codec.decompress(&packed, stream.len()), stream);
        let key = format!("{name}+{}", codec.name());
        report.int(&format!("{key}.bytes"), packed.len());
        report.int(&format!("{key}.compress_us"), (median_ns(|| { std::hint::black_box(codec.compress(stream)); }) / 1000) as usize);
        report.int(&format!("{key}.decompress_us"), (median_ns(|| { std::hint::black_box(codec.decompress(&packed, stream.len())); }) / 1000) as usize);
    }
}
