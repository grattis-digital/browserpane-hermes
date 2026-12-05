// SPDX-License-Identifier: BSD-3-Clause
//! Disposable diagnostic only: observes XDamage metadata, never pixel buffers.
//!
//! Prints one ready line, one line per damaged rectangle and one done line,
//! then exits zero once standard input is closed. Every violated expectation
//! aborts the process, so a harness can never mistake it for success.
mod record;
mod sys;
mod x11;

use std::{
    env,
    ffi::OsString,
    io::{self, BufWriter, Write},
    time::Instant,
};
use x11::{Display, Xid};

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
compile_error!("the Xlib and poll layouts are declared for 64-bit Linux only");

const DEADLINE_MS: f64 = 12000.0;
const POLL_MS: i32 = 100;
const MAX_EVENTS: u32 = 4096;
const MAX_RECTANGLES: u32 = 1024;

fn main() {
    sys::restore_default_sigpipe();
    let args: Vec<OsString> = env::args_os().collect();
    let token = env::var_os("BPANE_RENDER_PILOT");
    require(
        record::token_matches(&args, token.as_deref()),
        "one argument equal to the 36-byte BPANE_RENDER_PILOT token",
    );
    require(
        record::pipeline_test_display(
            env::var_os("BPANE_PIPELINE_TEST").as_deref(),
            env::var_os("DISPLAY").as_deref(),
        ),
        "BPANE_PIPELINE_TEST=1 and DISPLAY=:99",
    );
    let display = required(Display::open(c":99"), "X display opens");
    let event_base = required(display.damage_event_base(), "XDamage extension present");
    let root = display.root();
    require(
        display.size(root) == Some((record::WIDTH, record::HEIGHT)),
        "root window is 1280x720",
    );
    let damage = required(display.watch_damage(root), "damage object created");
    display.clear_damage(damage);
    display.sync();
    let mut discarded: u32 = 0;
    while display.pending() {
        display.next_event();
        discarded += 1;
        require(discarded <= MAX_EVENTS, "bounded startup events");
    }
    // Lines stay buffered until the explicit flushes, as with C stdio on a pipe.
    let mut output = BufWriter::with_capacity(128 * 1024, io::stdout().lock());
    let rectangles = observe(&display, event_base, damage, &mut output);
    emit(&mut output, &record::done(rectangles));
    display.destroy_damage(damage);
    drop(display);
    require(output.flush().is_ok(), "stdout flush");
}

/// Reports raw damage rectangles until standard input is readable or closed.
fn observe(display: &Display, event_base: i32, damage: Xid, output: &mut impl Write) -> u32 {
    emit(output, record::READY);
    require(output.flush().is_ok(), "stdout flush");
    let started = Instant::now();
    let elapsed_ms = || started.elapsed().as_secs_f64() * 1000.0;
    let (mut events, mut rectangles) = (0u32, 0u32);
    let mut stopped = false;
    while !stopped {
        require(elapsed_ms() < DEADLINE_MS, "finished before the deadline");
        let ready = required(sys::wait(display.connection(), POLL_MS), "poll succeeds");
        require(!ready.display_failed, "X connection stays healthy");
        stopped = ready.stop_requested;
        while display.pending() {
            let event = display.next_event();
            events += 1;
            require(events <= MAX_EVENTS, "bounded events");
            let Some((source, area)) = event.damage(event_base) else {
                continue;
            };
            require(
                source == damage,
                "notification is for the owned damage object",
            );
            if area.is_empty() {
                continue;
            }
            require(area.on_screen(), "rectangle inside the root window");
            emit(output, &area.record(elapsed_ms()));
            rectangles += 1;
            require(rectangles <= MAX_RECTANGLES, "bounded rectangles");
        }
        require(output.flush().is_ok(), "stdout flush");
    }
    rectangles
}

fn emit(output: &mut impl Write, line: &str) {
    require(writeln!(output, "{line}").is_ok(), "stdout write");
}

/// The C tool's `assert`: name the expectation on stderr and die by `SIGABRT`.
fn require(holds: bool, expectation: &str) {
    if !holds {
        eprintln!("bph-xdamage-observer: Assertion `{expectation}' failed.");
        std::process::abort();
    }
}

fn required<T>(value: Option<T>, expectation: &str) -> T {
    require(value.is_some(), expectation);
    value.unwrap_or_else(|| std::process::abort())
}
