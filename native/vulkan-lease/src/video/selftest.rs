// SPDX-License-Identifier: AGPL-3.0-only
//! The software NV12 oracle and the opt-in hardware encoder probe.

use std::io::Write;

use super::{VideoCodec, VideoGpu, VideoParams, VideoRect, rect_valid};
use crate::fixture::fixture_color;
use crate::pipeline::{FrameImage, Params, Pipeline};
use crate::require;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const SCENARIO: u32 = 3;

fn component(pixel: u32, channel: u32) -> u32 {
    (pixel >> (8 * (2 - channel))) & 255
}

/// BT.709 limited-range luma of one 0xRRGGBB pixel.
fn reference(pixel: u32) -> i32 {
    let [r, g, b] = [0, 1, 2].map(|channel| f64::from(component(pixel, channel)));
    (16.0 + (46.5594 * r + 156.6288 * g + 15.8118 * b) / 255.0).round() as i32
}

fn fixture_pair(pipeline: &Pipeline) -> [FrameImage; 2] {
    let frames = [
        pipeline.image_owned(WIDTH, HEIGHT),
        pipeline.image_owned(WIDTH, HEIGHT),
    ];
    pipeline.images_bind(&frames);
    pipeline.images_prepare(
        &frames,
        Params {
            width: WIDTH,
            height: HEIGHT,
            scenario: SCENARIO,
            spare: 0,
        },
    );
    frames
}

fn luma_check(bytes: &[u8], r: VideoRect, stride: u32, rows: u32) {
    for y in 0..rows {
        for x in 0..stride {
            let inside = x < r.w && y < r.h;
            let expected = if inside {
                reference(fixture_color(r.x + x, r.y + y, WIDTH, HEIGHT, SCENARIO))
            } else {
                16
            };
            require!((i32::from(bytes[(y * stride + x) as usize]) - expected).abs() <= 1);
        }
    }
}

fn chroma_check(bytes: &[u8], r: VideoRect, stride: u32, rows: u32) {
    for y in (0..rows).step_by(2) {
        for x in (0..stride).step_by(2) {
            let mut rgb = [0.0f64; 3];
            for yy in 0..2 {
                for xx in 0..2 {
                    let inside = x + xx < r.w && y + yy < r.h;
                    let pixel = if inside {
                        fixture_color(r.x + x + xx, r.y + y + yy, WIDTH, HEIGHT, SCENARIO)
                    } else {
                        0
                    };
                    for (channel, sum) in rgb.iter_mut().enumerate() {
                        *sum += f64::from(component(pixel, channel as u32)) / 1020.0;
                    }
                }
            }
            let u = (128.0 - 25.6642 * rgb[0] - 86.3358 * rgb[1] + 112.0 * rgb[2]).round() as i32;
            let v = (128.0 + 112.0 * rgb[0] - 101.7303 * rgb[1] - 10.2697 * rgb[2]).round() as i32;
            let at = (stride * rows + y / 2 * stride + x) as usize;
            require!(
                (i32::from(bytes[at]) - u).abs() <= 1 && (i32::from(bytes[at + 1]) - v).abs() <= 1
            );
        }
    }
}

/// Checks the GPU NV12 conversion against a CPU reference on llvmpipe.
pub fn video_gpu_test(pipeline: &Pipeline) {
    require!(pipeline.software);
    require!(rect_valid(VideoRect::default(), WIDTH, HEIGHT));
    require!(!rect_valid(
        VideoRect {
            x: 0,
            y: 0,
            w: 0,
            h: 64
        },
        WIDTH,
        HEIGHT
    ));
    require!(!rect_valid(
        VideoRect {
            x: u32::MAX,
            y: 0,
            w: 64,
            h: 64
        },
        WIDTH,
        HEIGHT
    ));
    require!(!rect_valid(
        VideoRect {
            x: 0,
            y: 0,
            w: 65,
            h: 64
        },
        WIDTH,
        HEIGHT
    ));
    let mut frames = fixture_pair(pipeline);
    let cases = [
        VideoRect {
            x: 0,
            y: 0,
            w: 1280,
            h: 720,
        },
        VideoRect {
            x: 14,
            y: 22,
            w: 642,
            h: 362,
        },
        VideoRect {
            x: 1216,
            y: 656,
            w: 64,
            h: 64,
        },
    ];
    for (case, rect) in cases.into_iter().enumerate() {
        let stride = (rect.w + 31) & !31;
        let rows = if case == 1 {
            rect.h
        } else {
            (rect.h + 15) & !15
        };
        let gpu = VideoGpu::open(pipeline, stride * rows * 3 / 2, None);
        require!(gpu.is_some());
        let Some(gpu) = gpu else { return };
        require!(gpu.convert(pipeline, &mut frames[1], VideoParams { rect, stride, rows }));
        luma_check(gpu.raw_bytes(), rect, stride, rows);
        chroma_check(gpu.raw_bytes(), rect, stride, rows);
        gpu.close(pipeline);
    }
    pipeline.image_destroy(&mut frames[0]);
    pipeline.image_destroy(&mut frames[1]);
    eprintln!("GPU NV12 oracle: crop, stride, padding, BT.709 luma/chroma passed");
}

/// Encodes five synthetic frames on the hardware encoder (`--video-probe`).
pub fn video_probe(pipeline: &Pipeline) -> i32 {
    require!(!pipeline.software);
    let mut frames = fixture_pair(pipeline);
    let path = std::env::var("BPANE_GPU_VIDEO_DEVICE")
        .unwrap_or_else(|_| "/dev/bpane-video-encode".into());
    let codec = VideoCodec::open(&path, 642, 362);
    require!(codec.is_some());
    let Some(mut codec) = codec else { return 1 };
    let gpu = VideoGpu::open(pipeline, codec.input_bytes, codec.dma_fd());
    require!(gpu.is_some());
    let Some(gpu) = gpu else { return 1 };
    let output = std::fs::File::create("/tmp/bpane-gpu-video.h264");
    require!(output.is_ok());
    let Ok(mut output) = output else { return 1 };
    let rect = VideoRect {
        x: 14,
        y: 22,
        w: 642,
        h: 362,
    };
    let mut total = 0usize;
    for frame in 0..5u64 {
        let params = VideoParams {
            rect,
            stride: codec.stride,
            rows: codec.rows,
        };
        require!(gpu.convert(pipeline, &mut frames[1], params));
        require!(codec.encode(1_000_000 + frame * 33_333));
        require!(output.write_all(codec.access_unit()).is_ok());
        total += codec.access_unit().len();
    }
    drop(output);
    gpu.close(pipeline);
    drop(codec);
    pipeline.image_destroy(&mut frames[0]);
    pipeline.image_destroy(&mut frames[1]);
    println!(
        "{{\"frames\":5,\"encodedBytes\":{total},\"rawCpuMappings\":0,\"validationErrors\":{}}}",
        pipeline.validation_errors()
    );
    0
}
