use crate::policy::{
    LeaseLayout, lease_is_enabled, mode_is_supported, renderer_is_v3d, screen_size_is_supported,
};

#[test]
fn only_bounded_progressive_60hz_modes_are_accepted() {
    let clock = 1280 * 720 * 60;
    assert!(mode_is_supported(1280, 720, 1280, 720, clock, false));
    assert!(mode_is_supported(
        1280,
        720,
        1280,
        720,
        1280 * 720 * 59,
        false
    ));
    assert!(mode_is_supported(
        1280,
        720,
        1280,
        720,
        1280 * 720 * 61,
        false
    ));
    assert!(mode_is_supported(
        1365,
        767,
        1500,
        800,
        1500 * 800 * 60,
        false
    ));
    assert!(!mode_is_supported(1280, 720, 1280, 720, clock, true));
    assert!(!mode_is_supported(
        1280,
        720,
        1280,
        720,
        1280 * 720 * 59 - 1,
        false
    ));
    assert!(!mode_is_supported(
        1280,
        720,
        1280,
        720,
        1280 * 720 * 61 + 1,
        false
    ));
    assert!(!mode_is_supported(1280, 720, 1279, 720, clock, false));
    assert!(!mode_is_supported(1280, 720, 1280, 719, clock, false));
    assert!(!mode_is_supported(31, 720, 1280, 720, clock, false));
    assert!(!mode_is_supported(8192, 8192, 8192, 8192, u32::MAX, false));
    assert!(!mode_is_supported(1280, 720, 0, 0, 0, false));
    assert!(!mode_is_supported(
        u16::MAX,
        u16::MAX,
        u16::MAX,
        u16::MAX,
        u32::MAX,
        false
    ));
}

#[test]
fn screen_size_requires_bounded_pixels_and_millimetres() {
    assert!(screen_size_is_supported(1280, 720, 1, 32767));
    assert!(screen_size_is_supported(32, 32, 338, 190));
    for (width, height, mm_width, mm_height) in [
        (31, 720, 338, 190),
        (1280, 8193, 338, 190),
        (8192, 8192, 338, 190),
        (1280, 720, 0, 190),
        (1280, 720, 338, 0),
        (1280, 720, 32768, 190),
        (1280, 720, 338, u32::MAX),
    ] {
        assert!(!screen_size_is_supported(
            width, height, mm_width, mm_height
        ));
    }
}

#[test]
fn renderer_must_be_hardware_v3d() {
    assert!(renderer_is_v3d(b"V3D 4.2.14.0"));
    assert!(renderer_is_v3d(b"Mesa V3D 7.1"));
    for renderer in [
        &b""[..],
        b"V3",
        b"v3d",
        b"llvmpipe (LLVM 19.1.7, 128 bits)",
        b"V3D via llvmpipe",
        b"softpipe",
    ] {
        assert!(!renderer_is_v3d(renderer));
    }
}

#[test]
fn lease_switches_reject_everything_but_exact_values() {
    assert!(lease_is_enabled(Some(b"1")));
    for value in [
        None,
        Some(&b""[..]),
        Some(b"0"),
        Some(b"true"),
        Some(b"11"),
        Some(b"1 "),
    ] {
        assert!(!lease_is_enabled(value));
    }
    assert_eq!(LeaseLayout::parse(None), Some(LeaseLayout::Legacy));
    assert_eq!(
        LeaseLayout::parse(Some(b"legacy")),
        Some(LeaseLayout::Legacy)
    );
    assert_eq!(LeaseLayout::parse(Some(b"uif")), Some(LeaseLayout::Uif));
    for value in [&b""[..], b"UIF", b"linear", b"uif ", b"legacy\0"] {
        assert_eq!(LeaseLayout::parse(Some(value)), None);
    }
}
