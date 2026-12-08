// SPDX-License-Identifier: AGPL-3.0-only
//! The host's tile groups (`BPANE_TILE_GROUP`) on whole frames, for the
//! three ways a batch can leave: no groups, every run of draw commands
//! grouped (`zstd-all`, and `zstd` in CPU mode) and runs that leave dense
//! QOI tiles out as they are (`zstd` in GPU mode). The rules are the host's
//! `tiles/group.rs`: zstd level 1 through one reused context, runs of at
//! least two commands and 512 raw bytes, a group only where it is smaller,
//! a tile dense from 1.5 image bytes a pixel. Every grouped batch is
//! expanded again and compared with the original commands.

use std::borrow::Cow;

use crate::frame::Frame;
use crate::full;
use crate::report::{Report, median_ns};

const TILES: u8 = 0x0B;
const GROUP: u8 = 0x0F;
const MIN_GROUP_RAW_BYTES: usize = 512;

#[derive(Clone, Copy, PartialEq)]
pub enum Policy {
    None,
    All,
    LeaveDense,
}

impl Policy {
    const ALL: [Self; 3] = [Self::None, Self::All, Self::LeaveDense];

    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::All => "all",
            Self::LeaveDense => "dense-out",
        }
    }
}

/// The command payloads of a framed batch.
pub fn payloads(stream: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < stream.len() {
        let length = u32::from_le_bytes(stream[at + 1..at + 5].try_into().unwrap()) as usize;
        out.push(stream[at + 5..at + 5 + length].to_vec());
        at += 5 + length;
    }
    out
}

fn member(payload: &[u8]) -> bool {
    matches!(payload.first(), Some(0x02 | 0x03 | 0x04 | 0x0C))
}

/// The host's `dense_qoi`: image bytes at least 3/2 of the pixels.
pub fn dense(payload: &[u8]) -> bool {
    if payload.first() != Some(&0x04) || payload.len() < 17 + 12 {
        return false;
    }
    let image = &payload[17..];
    let side = |at: usize| u64::from(u32::from_be_bytes(image[at..at + 4].try_into().unwrap()));
    let pixels = side(4) * side(8);
    pixels > 0 && image.len() as u64 * 2 >= pixels * 3
}

/// What one batch becomes. Commands that leave as they are stay borrowed,
/// as the host moves them, so timing a policy times its decisions and its
/// compression, not copies of the batch.
pub struct Grouped<'a> {
    pub payloads: Vec<Cow<'a, [u8]>>,
    pub groups: usize,
    /// Raw bytes inside groups: what the viewer expands.
    pub grouped_raw: usize,
    /// The largest run held before it could leave, in raw bytes.
    pub largest_run: usize,
}

pub fn group<'a>(compressor: &mut zstd::bulk::Compressor<'static>, batch: &'a [Vec<u8>], policy: Policy) -> Grouped<'a> {
    let mut out = Grouped { payloads: Vec::with_capacity(batch.len()), groups: 0, grouped_raw: 0, largest_run: 0 };
    let mut run: Vec<&'a [u8]> = Vec::new();
    for payload in batch {
        if policy != Policy::None && member(payload) && !(policy == Policy::LeaveDense && dense(payload)) {
            run.push(payload);
            continue;
        }
        flush(compressor, &mut run, &mut out);
        out.payloads.push(Cow::Borrowed(payload));
    }
    flush(compressor, &mut run, &mut out);
    out
}

fn flush<'a>(compressor: &mut zstd::bulk::Compressor<'static>, run: &mut Vec<&'a [u8]>, out: &mut Grouped<'a>) {
    let raw_bytes: usize = run.iter().map(|payload| 4 + payload.len()).sum();
    out.largest_run = out.largest_run.max(raw_bytes);
    if run.len() >= 2 && raw_bytes >= MIN_GROUP_RAW_BYTES {
        let mut raw = Vec::with_capacity(raw_bytes);
        for payload in run.iter() {
            raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            raw.extend_from_slice(payload);
        }
        let data = compressor.compress(&raw).expect("zstd");
        // Tag, codec, count, raw length, data length, data; five bytes of
        // frame header for each command it replaces.
        if 12 + data.len() + 5 < raw_bytes + run.len() {
            let mut group = vec![GROUP, 1];
            group.extend_from_slice(&(run.len() as u16).to_le_bytes());
            group.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            group.extend_from_slice(&(data.len() as u32).to_le_bytes());
            group.extend_from_slice(&data);
            out.payloads.push(Cow::Owned(group));
            out.groups += 1;
            out.grouped_raw += raw_bytes;
            run.clear();
            return;
        }
    }
    out.payloads.extend(run.drain(..).map(Cow::Borrowed));
}

/// The commands a grouped batch stands for, as a viewer expands it.
fn expanded(payloads: &[Cow<'_, [u8]>]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for payload in payloads {
        if payload.first() != Some(&GROUP) {
            out.push(payload.to_vec());
            continue;
        }
        let raw_len = u32::from_le_bytes(payload[4..8].try_into().unwrap()) as usize;
        let raw = zstd::bulk::decompress(&payload[12..], raw_len).expect("group expands");
        out.extend(payloads_of_raw(&raw));
    }
    out
}

fn payloads_of_raw(raw: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let length = u32::from_le_bytes(raw[at..at + 4].try_into().unwrap()) as usize;
        out.push(raw[at + 4..at + 4 + length].to_vec());
        at += 4 + length;
    }
    out
}

fn framed(payloads: &[Cow<'_, [u8]>]) -> Vec<u8> {
    let mut stream = Vec::new();
    for payload in payloads {
        stream.push(TILES);
        stream.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        stream.extend_from_slice(payload);
    }
    stream
}

/// Bytes, decision and compression time, groups and the largest held run
/// of each policy for the CPU host's and the GPU worker's QOI of a whole
/// frame; with `dir`, the grouped batches for `group-cost.ts`.
pub fn study(name: &str, frame: &Frame, dir: Option<&str>, report: &mut Report) {
    report.text("name", name);
    report.int("width", frame.width);
    report.int("height", frame.height);
    let (cpu, gpu) = full::streams(frame);
    let mut compressor = zstd::bulk::Compressor::new(1).expect("zstd context");
    for (kind, stream) in [("cpu", cpu), ("gpu", gpu)] {
        let batch = payloads(&stream);
        for policy in Policy::ALL {
            let grouped = group(&mut compressor, &batch, policy);
            assert!(expanded(&grouped.payloads) == batch, "a grouped batch differs from its commands");
            let key = format!("{kind}.{}", policy.name());
            let bytes = framed(&grouped.payloads);
            report.int(&format!("{key}.bytes"), bytes.len());
            report.int(&format!("{key}.groups"), grouped.groups);
            report.int(&format!("{key}.grouped_raw"), grouped.grouped_raw);
            report.int(&format!("{key}.largest_run"), grouped.largest_run);
            // Without groups the host does nothing to a batch.
            let ns = if policy == Policy::None {
                0
            } else {
                median_ns(|| {
                    std::hint::black_box(group(&mut compressor, &batch, policy));
                })
            };
            report.int(&format!("{key}.host_us"), (ns / 1000) as usize);
            if let Some(dir) = dir {
                std::fs::write(format!("{dir}/{name}.{kind}.{}.bin", policy.name()), bytes).expect("write");
            }
        }
        // What deciding alone costs: one look at each command's header.
        let ns = median_ns(|| {
            std::hint::black_box(batch.iter().filter(|payload| dense(payload)).count());
        });
        report.int(&format!("{kind}.decide_ns"), ns as usize);
        report.int(
            &format!("{kind}.dense_bytes"),
            batch.iter().filter(|payload| dense(payload)).map(|payload| 5 + payload.len()).sum(),
        );
    }
}
