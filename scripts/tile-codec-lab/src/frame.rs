// SPDX-License-Identifier: AGPL-3.0-only
//! Screenshots as opaque RGBA frames and their 64x64 grid tiles.

use std::fs::File;

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub struct Tile {
    pub width: usize,
    pub height: usize,
    /// Opaque RGBA rows of the tile, alpha forced to 255 as on the display.
    pub rgba: Vec<u8>,
}

pub fn load_png(path: &str) -> Frame {
    let decoder = png::Decoder::new(File::open(path).expect("open screenshot"));
    let mut reader = decoder.read_info().expect("png header");
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buffer).expect("png frame");
    let channels = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        other => panic!("unsupported screenshot colour type {other:?}"),
    };
    let (width, height) = (info.width as usize, info.height as usize);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in buffer[..width * height * channels].chunks_exact(channels) {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
    }
    Frame {
        width,
        height,
        rgba,
    }
}

impl Frame {
    /// The tiles of a `size` grid in row-major order, edge tiles at their
    /// real size, as both pipelines cut them.
    pub fn tiles(&self, size: usize) -> Vec<Tile> {
        let mut tiles = Vec::new();
        for y in (0..self.height).step_by(size) {
            for x in (0..self.width).step_by(size) {
                tiles.push(self.tile(x, y, size.min(self.width - x), size.min(self.height - y)));
            }
        }
        tiles
    }

    pub fn tile(&self, x: usize, y: usize, width: usize, height: usize) -> Tile {
        let mut rgba = Vec::with_capacity(width * height * 4);
        for row in y..y + height {
            let start = (row * self.width + x) * 4;
            rgba.extend_from_slice(&self.rgba[start..start + width * 4]);
        }
        Tile {
            width,
            height,
            rgba,
        }
    }
}

impl Tile {
    pub fn pixels(&self) -> usize {
        self.width * self.height
    }

    pub fn rgb(&self, index: usize) -> [u8; 3] {
        let at = index * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }

    pub fn flat(&self) -> bool {
        self.rgba.chunks_exact(4).all(|pixel| pixel == &self.rgba[..4])
    }

    /// Distinct colours, counted up to `cap + 1`.
    pub fn colours(&self, cap: usize) -> Vec<u32> {
        let mut seen: Vec<u32> = Vec::new();
        for pixel in self.rgba.chunks_exact(4) {
            let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]);
            if !seen.contains(&value) {
                seen.push(value);
                if seen.len() > cap {
                    break;
                }
            }
        }
        seen
    }

    /// The CPU host's `is_photo_like_tile` with its threshold of 16:
    /// more than sixteen distinct luminance values.
    pub fn photo_like(&self) -> bool {
        let mut seen = [0u64; 4];
        let mut count = 0;
        for pixel in self.rgba.chunks_exact(4) {
            let lum = ((u16::from(pixel[0]) + 2 * u16::from(pixel[1]) + u16::from(pixel[2])) >> 2) as u8;
            let bit = 1u64 << (lum & 63);
            if seen[usize::from(lum >> 6)] & bit == 0 {
                seen[usize::from(lum >> 6)] |= bit;
                count += 1;
                if count > 16 {
                    return true;
                }
            }
        }
        false
    }
}
