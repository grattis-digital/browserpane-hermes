// SPDX-License-Identifier: AGPL-3.0-only
//! General-purpose byte compressors a Pi could run over a whole batch.

use std::io::{Read, Write};

#[derive(Clone, Copy)]
pub enum Codec {
    Zstd(i32),
    Lz4,
    Deflate(u32),
}

impl Codec {
    pub const ALL: [Self; 5] = [
        Self::Zstd(1),
        Self::Zstd(3),
        Self::Lz4,
        Self::Deflate(1),
        Self::Deflate(6),
    ];

    pub fn name(self) -> String {
        match self {
            Self::Zstd(level) => format!("zstd{level}"),
            Self::Lz4 => "lz4".into(),
            Self::Deflate(level) => format!("deflate{level}"),
        }
    }

    pub fn compress(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Zstd(level) => zstd::bulk::compress(data, level).expect("zstd"),
            Self::Lz4 => lz4_flex::block::compress(data),
            Self::Deflate(level) => {
                let mut encoder = flate2::write::DeflateEncoder::new(
                    Vec::with_capacity(data.len() / 2),
                    flate2::Compression::new(level),
                );
                encoder.write_all(data).expect("deflate");
                encoder.finish().expect("deflate")
            }
        }
    }

    pub fn decompress(self, data: &[u8], size: usize) -> Vec<u8> {
        match self {
            Self::Zstd(_) => zstd::bulk::decompress(data, size).expect("unzstd"),
            Self::Lz4 => lz4_flex::block::decompress(data, size).expect("unlz4"),
            Self::Deflate(_) => {
                let mut out = Vec::with_capacity(size);
                flate2::read::DeflateDecoder::new(data)
                    .read_to_end(&mut out)
                    .expect("inflate");
                out
            }
        }
    }
}
