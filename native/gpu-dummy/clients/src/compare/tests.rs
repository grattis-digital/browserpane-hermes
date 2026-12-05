// SPDX-License-Identifier: AGPL-3.0-only
//! Hardware-free checks of the comparison kernel sources and CPU oracles.
//!
//! The kernels only run on a V3D render node. These tests pin the exact GLSL
//! text handed to the driver to the bytes of the C sources they were ported
//! from, so an accidental edit cannot silently change the measured shader.

use super::fixture::scenario_color;
use super::{COMPARE_VARIANTS, EDGES, NAMES, variant_parts};
use crate::lease::mask_words;

/// FNV-1a over the concatenated parts, as `glShaderSource` concatenates them.
fn fingerprint(parts: &[String]) -> (usize, u64) {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut length = 0;
    for byte in parts.iter().flat_map(|part| part.bytes()) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        length += 1;
    }
    (length, hash)
}

/// `(bytes, FNV-1a)` of every variant, computed from `compare-kernel.c` and
/// `lease-diff.c` before they were removed.
const C_FINGERPRINTS: [(usize, u64); COMPARE_VARIANTS] = [
    (925, 0xd9f3_1587_a168_705e),
    (970, 0x56c1_b85a_f57a_57f2),
    (970, 0xe236_4546_25d2_8c1f),
    (969, 0xf5d7_04b1_b104_ed32),
    (592, 0x4840_a54d_49bd_18ba),
    (1524, 0xad85_2489_fc5d_056f),
    (1548, 0xc076_4da2_a769_99f7),
];

#[test]
fn shader_sources_match_the_c_originals() {
    for (index, expected) in C_FINGERPRINTS.into_iter().enumerate() {
        assert_eq!(
            fingerprint(&variant_parts(index)),
            expected,
            "variant {}",
            NAMES[index]
        );
    }
}

#[test]
fn variants_keep_names_edges_and_defines() {
    assert_eq!(NAMES[0], "reference_cached");
    assert_eq!(NAMES[6], "probe_both64");
    assert_eq!(EDGES, [64, 64, 16, 8, 8, 64, 64]);
    assert_eq!(variant_parts(0).len(), 1);
    assert_eq!(variant_parts(2)[1], "#define EDGE 16\n");
    assert_eq!(variant_parts(5)[1], "#define EDGE 64\n");
    assert_eq!(
        variant_parts(6)[1],
        "#define EDGE 64\n#define BIDIRECTIONAL 1\n"
    );
    for index in 0..COMPARE_VARIANTS {
        assert!(variant_parts(index)[0].starts_with("#version 310 es\n"));
    }
}

#[test]
fn scenario_colors_follow_the_painted_fixture() {
    assert_eq!(scenario_color(0, 0, 1280, 720, 0), 0x123456);
    assert_eq!(scenario_color(4, 8, 1280, 720, 1), 0xabcdef);
    assert_eq!(scenario_color(27, 31, 1280, 720, 1), 0xabcdef);
    assert_eq!(scenario_color(28, 31, 1280, 720, 1), 0x123456);
    assert_eq!(scenario_color(4, 8, 1280, 720, 0), 0x123456);
    assert_eq!(scenario_color(700, 300, 1280, 720, 2), 0xfedcba);
    assert_eq!(scenario_color(1364, 766, 1365, 767, 3), 0xabcdef);
    assert_eq!(scenario_color(1363, 766, 1365, 767, 3), 0x123456);
}

#[test]
fn mask_words_use_native_word_order() {
    let mut bytes = [0u8; 64];
    bytes[..4].copy_from_slice(&1u32.to_ne_bytes());
    bytes[60..].copy_from_slice(&0x8000_0000u32.to_ne_bytes());
    let words = mask_words(&bytes);
    assert_eq!(words[0], 1);
    assert_eq!(words[15], 0x8000_0000);
    assert_eq!(words.iter().map(|word| word.count_ones()).sum::<u32>(), 2);
}
