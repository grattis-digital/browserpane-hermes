// SPDX-License-Identifier: AGPL-3.0-only

use super::super::VideoStats;
use super::super::video::{Refusal, refusal};
use super::VideoGate;
use crate::video::VideoRect;

const REGION: VideoRect = VideoRect {
    x: 80,
    y: 200,
    w: 960,
    h: 540,
};

#[test]
fn a_usable_region_has_no_refusal() {
    assert_eq!(
        refusal(true, false, 100.0, (1920, 1080), (1920, 1080), REGION),
        None
    );
    // No region fits any frame: it is the absence of video.
    let none = VideoRect::default();
    let frame = (1920, 1080);
    assert_eq!(refusal(true, false, 0.0, frame, frame, none), None);
}

#[test]
fn each_refusal_is_named_in_order() {
    let frame = (1920, 1080);
    assert_eq!(
        refusal(false, false, 0.0, frame, frame, REGION),
        Some(Refusal::Disabled)
    );
    assert_eq!(
        refusal(true, true, 0.0, frame, frame, REGION),
        Some(Refusal::Failed)
    );
    assert_eq!(
        refusal(true, false, 701.0, frame, frame, REGION),
        Some(Refusal::Stale)
    );
    // The host named the size its session started with, not the display's.
    assert_eq!(
        refusal(true, false, 0.0, (1280, 720), frame, REGION),
        Some(Refusal::Size)
    );
    let outside = VideoRect { x: 1000, ..REGION };
    assert_eq!(
        refusal(true, false, 0.0, frame, frame, outside),
        Some(Refusal::Bounds)
    );
}

#[test]
fn the_gate_counts_wanted_captures_by_reason() {
    let mut gate = VideoGate::new(true);
    assert!(!gate.due(60_000.0));
    gate.hint(true);
    gate.hint(true);
    gate.hint(false);
    gate.capture(false, Some(Refusal::Stale));
    gate.capture(true, None);
    gate.capture(true, Some(Refusal::Size));
    gate.capture(true, Some(Refusal::Size));
    gate.authorized();
    assert!(!gate.due(59_999.0));
    assert!(gate.due(60_000.0));
    assert_eq!(
        gate.report(60_000.0),
        "GPU video gate: hints=2 cleared=1 used=1 disabled=0 failed=0 stale=0 size=2 bounds=0 authorized=1"
    );
    assert!(!gate.due(130_000.0), "nothing new to report");
    gate.hint(true);
    let worker = VideoStats {
        opens: 2,
        failures: 1,
        frames: 30,
        discarded: 3,
        ..VideoStats::default()
    };
    assert_eq!(
        gate.closing(130_000.0, &worker).unwrap(),
        "GPU video gate: hints=1 cleared=0 used=0 disabled=0 failed=0 stale=0 size=0 bounds=0 authorized=0 encoderOpens=2 encoderFailures=1 frames=30 discarded=3 closing=true"
    );
}

#[test]
fn a_disabled_gate_is_silent() {
    let mut gate = VideoGate::new(false);
    gate.hint(true);
    assert!(!gate.due(1e9));
    assert_eq!(gate.closing(1e9, &VideoStats::default()), None);
}
