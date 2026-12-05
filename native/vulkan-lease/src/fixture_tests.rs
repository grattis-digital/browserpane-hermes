// SPDX-License-Identifier: AGPL-3.0-only
//! Pins the CPU fixture to values computed from the original C definition.

use super::fixture_color;

fn checksum(width: u32, height: u32, scenario: u32) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for y in 0..height {
        for x in 0..width {
            for byte in fixture_color(x, y, width, height, scenario).to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

#[test]
fn spot_values_match_the_c_fixture() {
    assert_eq!(fixture_color(0, 0, 1280, 720, 0), 0x223344);
    assert_eq!(fixture_color(100, 60, 1280, 720, 0), 0x123456);
    assert_eq!(fixture_color(100, 80, 1280, 720, 0), 0x315779);
    assert_eq!(fixture_color(5, 80, 1280, 720, 0), 0x84a2c6);
    assert_eq!(fixture_color(5, 9, 1280, 720, 1), 0xabcdef);
    assert_eq!(
        fixture_color(1279, 719, 1280, 720, 3),
        fixture_color(1279, 719, 1280, 720, 0) ^ 1
    );
    assert_eq!(fixture_color(110, 110, 1280, 720, 4), 0xaccdef);
    assert_eq!(fixture_color(300, 715, 1280, 720, 4), 0x365478);
    assert_eq!(
        fixture_color(300, 100, 1280, 720, 4),
        fixture_color(300, 113, 1280, 720, 0)
    );
    assert_eq!(
        fixture_color(130, 130, 1280, 720, 5),
        fixture_color(66, 130, 1280, 720, 0)
    );
    assert_eq!(
        fixture_color(129, 130, 1280, 720, 7),
        (1 << 16) | (2 << 8) | 3
    );
    assert_eq!(fixture_color(1279, 719, 1280, 720, 8), 0xfedcbb);
}

#[test]
fn scenarios_differ_from_the_base_frame_only_where_defined() {
    let base = checksum(256, 256, 0);
    for scenario in 1..=8 {
        assert_ne!(checksum(256, 256, scenario), base, "scenario {scenario}");
    }
    for y in 0..48 {
        for x in 0..256 {
            assert_eq!(
                fixture_color(x, y, 256, 256, 4),
                fixture_color(x, y, 256, 256, 0)
            );
        }
    }
}
