use crate::policy::{
    AUTO_FULL_RATE_MAX_PIXELS, InvalidRefresh, LeaseLayout, Refresh, lease_is_enabled,
    mode_is_retimed, mode_is_supported, refresh_override, renderer_is_v3d, retimed_dot_clock,
    screen_size_is_supported,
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

#[test]
fn refresh_override_is_off_by_default_and_rejects_other_spellings() {
    assert_eq!(refresh_override(None), Ok(Refresh::Native));
    assert_eq!(refresh_override(Some(b"60")), Ok(Refresh::Native));
    assert_eq!(refresh_override(Some(b"10")), Ok(Refresh::Fixed(10)));
    assert_eq!(refresh_override(Some(b"30")), Ok(Refresh::Fixed(30)));
    assert_eq!(refresh_override(Some(b"59")), Ok(Refresh::Fixed(59)));
    assert_eq!(refresh_override(Some(b"auto")), Ok(Refresh::BySize));
    for value in [
        &b""[..],
        b"Auto",
        b"AUTO",
        b"auto ",
        b"auto\0",
        b"aut",
        b"0",
        b"9",
        b"09",
        b"61",
        b"99",
        b"120",
        b"30 ",
        b" 30",
        b"+30",
        b"3O",
        b"30.0",
        b"30\0",
        b"\xff\xff",
    ] {
        assert_eq!(refresh_override(Some(value)), Err(InvalidRefresh));
    }
}

#[test]
fn auto_refresh_halves_the_rate_of_modes_larger_than_720p() {
    assert_eq!(Refresh::Native.for_size(1920, 1080), None);
    assert_eq!(Refresh::Fixed(45).for_size(640, 480), Some(45));
    assert_eq!(Refresh::Fixed(45).for_size(1920, 1080), Some(45));
    // Every size gets the driver's copy, also at 60 Hz.
    assert_eq!(Refresh::BySize.for_size(32, 32), Some(60));
    assert_eq!(Refresh::BySize.for_size(1280, 720), Some(60));
    assert_eq!(Refresh::BySize.for_size(720, 1280), Some(60));
    assert_eq!(Refresh::BySize.for_size(1281, 720), Some(30));
    assert_eq!(Refresh::BySize.for_size(1365, 767), Some(30));
    assert_eq!(Refresh::BySize.for_size(1920, 1080), Some(30));
    assert_eq!(Refresh::BySize.for_size(8192, 8192), Some(30));
    assert_eq!(AUTO_FULL_RATE_MAX_PIXELS, 921_600);
    // Each rate is one the retimed-mode policy accepts for a real mode.
    for (w, h) in [(1280, 720), (1920, 1080)] {
        let hz = Refresh::BySize.for_size(w, h).unwrap();
        let clock = retimed_dot_clock(w, h, hz).unwrap();
        assert!(mode_is_retimed(w, h, w, h, clock, false, hz));
    }
    assert_eq!(Refresh::default(), Refresh::Native);
}

#[test]
fn a_retimed_mode_keeps_its_shape_and_refreshes_at_exactly_the_override() {
    // The host's CVT mode for 1280x720: 74.5 MHz over 1664x748, about 59.86 Hz.
    assert!(mode_is_supported(1280, 720, 1664, 748, 74_500_000, false));
    let clock = retimed_dot_clock(1664, 748, 30).unwrap();
    assert_eq!(clock, 1664 * 748 * 30);
    assert!(mode_is_retimed(1280, 720, 1664, 748, clock, false, 30));
    // Not acceptable as a client mode, and only at the configured rate.
    assert!(!mode_is_supported(1280, 720, 1664, 748, clock, false));
    assert!(!mode_is_retimed(1280, 720, 1664, 748, clock, false, 20));
    assert!(!mode_is_retimed(1280, 720, 1664, 748, clock + 1, false, 30));
    assert!(!mode_is_retimed(1280, 720, 1664, 748, clock, true, 30));
    assert!(!mode_is_retimed(
        1280,
        720,
        1279,
        748,
        1279 * 748 * 30,
        false,
        30
    ));
    assert!(!mode_is_retimed(31, 720, 1664, 748, clock, false, 30));
    // Every accepted rate fits the 32-bit dot clock for the largest totals.
    assert_eq!(retimed_dot_clock(u16::MAX, u16::MAX, 2), None);
    assert_eq!(retimed_dot_clock(0, 748, 30), None);
    assert_eq!(retimed_dot_clock(8192, 8192, 59), Some(8192 * 8192 * 59));
}
