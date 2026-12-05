// SPDX-License-Identifier: AGPL-3.0-only
//! Independent receiving-side oracle for standard QOI, not a CPU encoder.

const ENDING: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];

fn channels(value: u32) -> [i32; 4] {
    value.to_le_bytes().map(i32::from)
}

/// Decodes one RGBA QOI image of at most 64x64 pixels.
///
/// Returns the pixels (`0xAABBGGRR`), width and height, or `None` for any
/// malformed, truncated or over-long stream.
pub fn qoi_decode(data: &[u8]) -> Option<(Vec<u32>, u32, u32)> {
    let size = data.len();
    if size < 23 || &data[..4] != b"qoif" || data[12] != 4 || data[13] != 0 {
        return None;
    }
    if [4, 5, 6, 8, 9, 10].iter().any(|&index| data[index] != 0) {
        return None;
    }
    let (w, h) = (usize::from(data[7]), usize::from(data[11]));
    if w == 0 || w > 64 || h == 0 || h > 64 {
        return None;
    }
    let total = w * h;
    let mut out = Vec::with_capacity(total);
    let (mut index, mut value, mut at) = ([0u32; 64], 0xff00_0000u32, 14usize);
    while out.len() < total && at < size - 8 {
        let tag = data[at];
        at += 1;
        let mut run = 1;
        let [mut r, mut g, mut b, mut a] = channels(value);
        if tag == 0xfe || tag == 0xff {
            let n = if tag == 0xfe { 3 } else { 4 };
            if at + n > size - 8 {
                return None;
            }
            (r, g, b) = (
                i32::from(data[at]),
                i32::from(data[at + 1]),
                i32::from(data[at + 2]),
            );
            if n == 4 {
                a = i32::from(data[at + 3]);
            }
            at += n;
        } else if tag & 0xc0 == 0 {
            [r, g, b, a] = channels(index[usize::from(tag)]);
        } else if tag & 0xc0 == 0x40 {
            r += i32::from((tag >> 4) & 3) - 2;
            g += i32::from((tag >> 2) & 3) - 2;
            b += i32::from(tag & 3) - 2;
        } else if tag & 0xc0 == 0x80 {
            if at >= size - 8 {
                return None;
            }
            let (dg, next) = (i32::from(tag & 63) - 32, data[at]);
            at += 1;
            r += dg + i32::from(next >> 4) - 8;
            g += dg;
            b += dg + i32::from(next & 15) - 8;
        } else {
            run = usize::from(tag & 63) + 1;
        }
        let [r, g, b, a] = [r, g, b, a].map(|channel| (channel & 255) as u32);
        value = r | (g << 8) | (b << 16) | (a << 24);
        index[((r * 3 + g * 5 + b * 7 + a * 11) % 64) as usize] = value;
        if run > total - out.len() {
            return None;
        }
        out.extend(std::iter::repeat_n(value, run));
    }
    if out.len() != total || at + 8 != size || data[at..] != ENDING {
        return None;
    }
    Some((out, w as u32, h as u32))
}
