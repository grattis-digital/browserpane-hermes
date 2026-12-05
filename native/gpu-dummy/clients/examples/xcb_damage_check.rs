// SPDX-License-Identifier: AGPL-3.0-only
//! Disposable-display check of the hand-encoded X DAMAGE requests.
//!
//! Run inside a software-fixture container (`DISPLAY` set, no GPU needed):
//! it creates a watch on the root window, paints, expects a `DamageNotify`,
//! acknowledges it, expects silence, and repeats once.

use bpane_gpu_clients::clock::{now_ms, pause_ms};
use bpane_gpu_clients::painter::RootPainter;
use bpane_gpu_clients::xcb_damage::{DamageWatch, poll_event_code};

/// Counts notifications and requires that no X error (code zero) arrives.
fn drain(connection: &xcb::Connection, watch: &DamageWatch) -> u32 {
    let mut notifications = 0;
    while let Some(code) = poll_event_code(connection) {
        assert!(code != 0, "X error event");
        notifications += u32::from(code == watch.event_code());
    }
    notifications
}

fn wait_for_damage(connection: &xcb::Connection, watch: &DamageWatch) -> u32 {
    let deadline = now_ms() + 2000.0;
    loop {
        let notifications = drain(connection, watch);
        if notifications != 0 || now_ms() > deadline {
            return notifications;
        }
        pause_ms(5);
    }
}

fn main() {
    let (connection, _screen) = xcb::Connection::connect(None).expect("DISPLAY");
    let painter = RootPainter::create(&connection).expect("screen");
    let root = connection
        .get_setup()
        .roots()
        .next()
        .expect("screen")
        .root();
    let watch = DamageWatch::create(&connection, root).expect("DAMAGE watch");
    for round in 0..2u32 {
        painter.paint(0x102030 + round, 8, 8, 16, 16);
        assert!(painter.flush());
        assert!(
            wait_for_damage(&connection, &watch) >= 1,
            "no DamageNotify after painting"
        );
        watch.subtract_all(&connection);
        assert!(painter.flush());
        pause_ms(100);
        assert!(
            drain(&connection, &watch) == 0,
            "damage reported without a change"
        );
    }
    watch.destroy(&connection);
    assert!(painter.flush());
    pause_ms(50);
    assert!(drain(&connection, &watch) == 0);
    assert!(connection.has_error().is_ok());
    println!("xcb_damage=passed event_code={}", watch.event_code());
}
