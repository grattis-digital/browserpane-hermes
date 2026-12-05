// SPDX-License-Identifier: BSD-3-Clause
//! Pure admission rules and output records, kept apart from X11 and I/O.
use std::ffi::{OsStr, OsString, c_short, c_ushort};

/// The only root geometry this diagnostic accepts.
pub(crate) const WIDTH: u32 = 1280;
pub(crate) const HEIGHT: u32 = 720;
pub(crate) const READY: &str = "{\"ready\":true,\"width\":1280,\"height\":720}";

/// Damaged rectangle with the field order and types of Xlib's `XRectangle`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area {
    pub x: c_short,
    pub y: c_short,
    pub width: c_ushort,
    pub height: c_ushort,
}

impl Area {
    pub(crate) fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub(crate) fn on_screen(self) -> bool {
        let (x, y) = (i64::from(self.x), i64::from(self.y));
        x >= 0
            && y >= 0
            && x + i64::from(self.width) <= i64::from(WIDTH)
            && y + i64::from(self.height) <= i64::from(HEIGHT)
    }

    /// One JSON line; `ms` is relative to the observer's own ready time.
    pub(crate) fn record(self, ms: f64) -> String {
        let Self {
            x,
            y,
            width,
            height,
        } = self;
        format!("{{\"ms\":{ms:.3},\"x\":{x},\"y\":{y},\"width\":{width},\"height\":{height}}}")
    }
}

pub(crate) fn done(rectangles: u32) -> String {
    format!("{{\"done\":true,\"rectangles\":{rectangles}}}")
}

/// Exactly one argument that equals the 36-byte pilot token in the environment.
pub(crate) fn token_matches(args: &[OsString], token: Option<&OsStr>) -> bool {
    match (args, token) {
        ([_, argument], Some(token)) => token.len() == 36 && argument == token,
        _ => false,
    }
}

/// Only the pipeline test's own display, never an operator or host display.
pub(crate) fn pipeline_test_display(test: Option<&OsStr>, display: Option<&OsStr>) -> bool {
    test == Some(OsStr::new("1")) && display == Some(OsStr::new(":99"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "01234567-89ab-cdef-0123-456789abcdef";

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn area(x: i16, y: i16, width: u16, height: u16) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn records_keep_the_c_printf_text() {
        assert_eq!(READY, r#"{"ready":true,"width":1280,"height":720}"#);
        assert_eq!(
            area(32, 96, 24, 24).record(705.348),
            r#"{"ms":705.348,"x":32,"y":96,"width":24,"height":24}"#
        );
        assert_eq!(
            area(0, 0, 1280, 720).record(10.0),
            r#"{"ms":10.000,"x":0,"y":0,"width":1280,"height":720}"#
        );
        assert_eq!(
            area(1, 2, 3, 4).record(0.0625),
            r#"{"ms":0.062,"x":1,"y":2,"width":3,"height":4}"#
        );
        assert_eq!(done(11), r#"{"done":true,"rectangles":11}"#);
    }

    #[test]
    fn only_non_empty_rectangles_inside_the_root_are_reported() {
        assert!(area(0, 0, 0, 5).is_empty() && area(0, 0, 5, 0).is_empty());
        assert!(!area(0, 0, 1, 1).is_empty());
        assert!(area(0, 0, 1280, 720).on_screen() && area(1279, 719, 1, 1).on_screen());
        for outside in [
            area(-1, 0, 1, 1),
            area(0, -1, 1, 1),
            area(1280, 0, 1, 1),
            area(0, 720, 1, 1),
            area(1, 0, 1280, 1),
            area(0, 1, 1, 720),
            area(i16::MAX, i16::MAX, u16::MAX, u16::MAX),
        ] {
            assert!(!outside.on_screen(), "{outside:?}");
        }
    }

    #[test]
    fn token_and_display_admission_is_exact() {
        let token = Some(OsStr::new(TOKEN));
        assert!(token_matches(&args(&["observer", TOKEN]), token));
        assert!(!token_matches(&args(&["observer"]), token));
        assert!(!token_matches(&args(&["observer", TOKEN, TOKEN]), token));
        assert!(!token_matches(&args(&["observer", TOKEN]), None));
        assert!(!token_matches(
            &args(&["observer", &TOKEN[1..]]),
            Some(OsStr::new(&TOKEN[1..]))
        ));
        assert!(!token_matches(
            &args(&["observer", "01234567-89ab-cdef-0123-456789abcdee"]),
            token
        ));
        let (one, display) = (Some(OsStr::new("1")), Some(OsStr::new(":99")));
        assert!(pipeline_test_display(one, display));
        assert!(!pipeline_test_display(None, display));
        assert!(!pipeline_test_display(Some(OsStr::new("true")), display));
        assert!(!pipeline_test_display(one, None));
        assert!(!pipeline_test_display(one, Some(OsStr::new(":0"))));
    }
}
