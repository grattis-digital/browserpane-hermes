// SPDX-License-Identifier: AGPL-3.0-only
//! Disposable display only: deterministic moving pixels, no browser/profile.
//!
//! Drives a 30 Hz synthetic video rectangle on the root window, sends viewer
//! region hints and deliberately delayed tile acknowledgements to the live GPU
//! tail socket, and checks the resulting H.264 cadence.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::painter::RootPainter;

const SOCKET: &str = "/tmp/.X11-unix/bpane-gpu-tail.sock";
const PAYLOAD_LIMIT: usize = 9 * 1024 * 1024;

fn u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn u16_le(bytes: &[u8]) -> u32 {
    u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// Waits up to `timeout_ms` for readable data; aborts on a poll error.
fn readable(stream: &UnixStream, timeout_ms: i32) -> bool {
    let mut fd = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `fd` is one valid pollfd for the duration of the call.
    let ready = unsafe { libc::poll(&mut fd, 1, timeout_ms) };
    assert!(ready >= 0);
    ready > 0
}

fn exact(stream: &mut UnixStream, mut buffer: &mut [u8]) {
    while !buffer.is_empty() {
        assert!(readable(stream, 2000));
        let got = stream.read(buffer).unwrap_or(0);
        assert!(got > 0);
        buffer = &mut buffer[got..];
    }
}

/// Protocol state and counters accumulated over the twelve-second run.
#[derive(Default)]
struct Cadence {
    ack: [u8; 16],
    rect: [u32; 4],
    batches: u32,
    video: u32,
    moved: u32,
    after_exit: u32,
    measured: u32,
    last_pts: u64,
    ack_at: f64,
    last_video: f64,
    max_gap: f64,
    pending: bool,
    inside: bool,
}

impl Cadence {
    fn video_frame(&mut self, payload: &[u8], t: f64) {
        let n = payload.len();
        assert!(
            !self.inside && (29..=1_048_600).contains(&n) && payload[0] == 2 && payload[1] == 0
        );
        for (index, expected) in self.rect.iter().enumerate() {
            assert!(u16_le(&payload[2 + 2 * index..]) == *expected);
        }
        assert!(
            self.rect[2] != 0 && u16_le(&payload[10..]) == 1280 && u16_le(&payload[12..]) == 720
        );
        let pts = u64::from(u32_le(&payload[14..])) | (u64::from(u32_le(&payload[18..])) << 32);
        assert!(pts > self.last_pts);
        self.last_pts = pts;
        self.video += 1;
        if (2000.0..7000.0).contains(&t) {
            self.measured += 1;
            if self.last_video != 0.0 && t - self.last_video > self.max_gap {
                self.max_gap = t - self.last_video;
            }
            self.last_video = t;
        }
        if (8500.0..9800.0).contains(&t) {
            assert!(self.rect[0] == 160);
            self.moved += 1;
        }
        if t >= 11000.0 {
            self.after_exit += 1;
        }
    }

    fn tile_message(&mut self, payload: &[u8], t: f64) {
        let n = payload.len();
        match payload[0] {
            13 => {
                assert!(!self.inside && n == 14);
                self.inside = true;
                self.ack[2..14].copy_from_slice(&payload[2..14]);
            }
            5 => {
                assert!(self.inside && n == 9);
                for (index, value) in self.rect.iter_mut().enumerate() {
                    *value = u16_le(&payload[1 + 2 * index..]);
                }
            }
            6 => {
                assert!(self.inside && n == 5 && u32_le(&payload[1..]) == u32_le(&self.ack[10..]));
                self.inside = false;
                self.pending = true;
                self.ack_at = t + 250.0;
                self.batches += 1;
            }
            _ => assert!(self.inside),
        }
    }
}

fn hint_message(t: f64, left: u32) -> [u8; 16] {
    let mut hint = [0u8; 16];
    (hint[0], hint[1]) = (0x10, 1);
    let visible = t < 10000.0;
    let region = if visible {
        [left, 64, 640, 360]
    } else {
        [0; 4]
    };
    for (index, value) in region.into_iter().chain([1280, 720]).enumerate() {
        hint[2 + 2 * index..4 + 2 * index].copy_from_slice(&(value as u16).to_le_bytes());
    }
    hint
}

fn run(painter: &RootPainter<'_>, stream: &mut UnixStream) -> Cadence {
    let mut payload = vec![0u8; PAYLOAD_LIMIT];
    let mut state = Cadence::default();
    (state.ack[0], state.ack[1]) = (0x0e, 1);
    let (start, mut paint_at, mut hint_at) = (now_ms(), 0.0, 0.0);
    while now_ms() - start < 12000.0 {
        let t = now_ms() - start;
        let left = if t < 8000.0 { 32 } else { 160 };
        if t >= paint_at {
            let color = if (t / 250.0) as u32 % 2 == 1 {
                0xd22823
            } else {
                0x1eb432
            };
            painter.paint(color, left, 64, 640, 360);
            painter.flush();
            paint_at = t + 1000.0 / 30.0;
        }
        if t >= hint_at {
            assert!(stream.write(&hint_message(t, left)).ok() == Some(16));
            hint_at = t + 100.0;
        }
        if state.pending && t >= state.ack_at {
            assert!(stream.write(&state.ack).ok() == Some(16));
            state.pending = false;
        }
        if !readable(stream, 2) {
            continue;
        }
        let mut header = [0u8; 5];
        exact(stream, &mut header);
        let n = u32_le(&header[1..]) as usize;
        assert!(n != 0 && n <= PAYLOAD_LIMIT);
        exact(stream, &mut payload[..n]);
        if header[0] == 0x80 {
            state.video_frame(&payload[..n], t);
        } else {
            assert!(header[0] == 11);
            state.tile_message(&payload[..n], t);
        }
    }
    state
}

fn main() {
    // SAFETY: restores the default SIGPIPE action before any other thread or
    // socket exists, so a vanished peer ends this probe as it ended the C one.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    assert!(std::env::var("BPANE_GPU_VIDEO_TEST").is_ok_and(|value| value == "1"));
    // SAFETY: getuid has no preconditions and cannot fail.
    assert!(unsafe { libc::getuid() } == 10000);
    let connection = xcb::Connection::connect(None);
    assert!(connection.is_ok(), "x && !xcb_connection_has_error(x)");
    let connection = connection.expect("checked above").0;
    let painter = RootPainter::create(&connection);
    assert!(
        painter
            .as_ref()
            .is_some_and(|painter| painter.setup_size() == (1280, 720))
    );
    let painter = painter.expect("checked above");
    let stream = UnixStream::connect(SOCKET);
    assert!(stream.is_ok(), "connect {SOCKET}");
    let mut stream = stream.expect("checked above");
    let state = run(&painter, &mut stream);
    drop(stream);
    drop(connection);
    println!(
        "{{\"videoFrames\":{},\"tileBatches\":{},\"delayedTileAckMs\":250,\"measuredFps\":{:.2},\"maxGapMs\":{:.2},\"movedFrames\":{},\"afterExitFrames\":{}}}",
        state.video,
        state.batches,
        f64::from(state.measured) / 5.0,
        state.max_gap,
        state.moved,
        state.after_exit
    );
    assert!(state.measured >= 100 && state.video > state.batches * 3);
    assert!(state.moved >= 15 && state.after_exit == 0);
}
