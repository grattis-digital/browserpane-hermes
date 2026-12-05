// SPDX-License-Identifier: AGPL-3.0-only
//! Hardware-only frame-lease protocol, immutability and exact-comparison probe.

mod scroll;

use bpane_gpu_clients::clock::now_ms;
use bpane_gpu_clients::lease::{LeaseConnection, LeaseFrame, LeaseGpu, lease_diff, lease_pixels};
use bpane_gpu_clients::lease_wire::{OP_ACQUIRE, OP_QUERY, OP_RELEASE, STATUS_BUSY, STATUS_OK};
use bpane_gpu_clients::painter::RootPainter;
use bpane_gpu_clients::xdisplay::XDisplay;
use bpane_gpu_clients::xerror;

const BACKGROUND: u32 = 0x123456;

/// The probe's first connection with its root GC and the GLES consumer.
struct Probe<'c> {
    connection: &'c LeaseConnection,
    painter: RootPainter<'c>,
    gpu: &'c LeaseGpu,
}

impl Probe<'_> {
    fn acquire_imported(&self) -> LeaseFrame {
        let mut frame = self.connection.acquire(STATUS_OK);
        self.gpu.import(&mut frame);
        frame
    }

    fn pixels(&self, frame: &LeaseFrame, patch: u32) {
        lease_pixels(self.gpu.gl(), frame, BACKGROUND, patch);
    }

    fn finish(&self, mut frame: LeaseFrame) {
        self.gpu.destroy(&mut frame);
        self.connection.release(&mut frame);
    }

    fn malformed(&self, frame: &LeaseFrame) {
        let c = self.connection;
        c.expect_error(OP_QUERY, None, 4, xerror::LENGTH);
        c.expect_error(OP_QUERY, None, 12, xerror::LENGTH);
        c.expect_error(OP_QUERY, None, 20, xerror::LENGTH);
        c.expect_error(255, None, 16, xerror::REQUEST);
        c.expect_error(OP_QUERY, Some(&frame.wire), 16, xerror::VALUE);
        let mut token = frame.wire;
        token.lease = token.lease.wrapping_add(1);
        c.expect_error(OP_RELEASE, Some(&token), 16, xerror::VALUE);
        token = frame.wire;
        token.generation = token.generation.wrapping_add(1);
        c.expect_error(OP_RELEASE, Some(&token), 16, xerror::VALUE);
        token = frame.wire;
        token.slot = 3;
        c.expect_error(OP_RELEASE, Some(&token), 16, xerror::VALUE);
        let other = LeaseConnection::connect();
        other.request(OP_QUERY, None, 16);
        other.expect_error(OP_ACQUIRE, None, 16, xerror::ACCESS);
        other.expect_error(OP_RELEASE, Some(&frame.wire), 16, xerror::ACCESS);
    }

    /// Negative requests, the three-slot limit and stale-token rejection.
    /// Returns the still-held second frame and the cold comparison time.
    fn protocol(&self) -> (LeaseFrame, f64) {
        self.painter.paint(BACKGROUND, 0, 0, 1280, 720);
        let mut first = self.connection.acquire(STATUS_OK);
        assert!(first.wire.copied_pixels == 1280 * 720);
        self.gpu.import(&mut first);
        self.pixels(&first, BACKGROUND);
        self.malformed(&first);
        self.painter.paint(0xabcdef, 4, 8, 24, 24);
        let mut second = self.connection.acquire(STATUS_OK);
        assert!(second.wire.copied_pixels == 1280 * 720);
        assert!(second.wire.generation == first.wire.generation);
        self.gpu.import(&mut second);
        self.pixels(&first, BACKGROUND);
        self.pixels(&second, 0xabcdef);
        let cold = lease_diff(self.gpu.gl(), &second, &first, 1);
        let mut video = self.connection.acquire(STATUS_OK);
        assert!(video.wire.slot == 2);
        self.gpu.import(&mut video);
        self.pixels(&video, 0xabcdef);
        self.connection.acquire(STATUS_BUSY);
        self.finish(video);
        let stale = first.wire;
        self.finish(first);
        self.connection
            .expect_error(OP_RELEASE, Some(&stale), 16, xerror::VALUE);
        (second, cold.compare_ms)
    }

    /// Keep one immutable previous frame. Alternate slots and rapidly reverse
    /// content; compare exact GPU pixels, not input-derived scroll guesses.
    fn steady_state(&self, second: LeaseFrame, cold_ms: f64) -> u32 {
        let mut same = self.connection.acquire(STATUS_OK);
        assert!(same.wire.copied_pixels == 4096);
        self.gpu.import(&mut same);
        lease_diff(self.gpu.gl(), &same, &second, 0);
        self.pixels(&same, 0xabcdef);
        self.finish(second);
        print!(
            "{{\"width\":1280,\"height\":720,\"metadataBytes\":64,\"coldCompareMs\":{cold_ms:.6},\"samples\":["
        );
        let mut patch = 0;
        for index in 0..20 {
            patch = if index % 2 == 1 { 0xabcdef } else { 0xfedcba };
            let begin = now_ms();
            self.painter.paint(patch, 4, 8, 24, 24);
            let mut fresh = self.connection.acquire(STATUS_OK);
            let acquired = now_ms();
            assert!(
                fresh.wire.copied_pixels == 4096 && fresh.wire.generation == same.wire.generation
            );
            self.gpu.import(&mut fresh);
            let imported = now_ms();
            let timing = lease_diff(self.gpu.gl(), &fresh, &same, 1);
            // Full CPU oracle intentionally outside measured comparison/handoff.
            self.pixels(&fresh, patch);
            if index >= 4 {
                print!(
                    "{}{{\"acquireMs\":{:.6},\"importMs\":{:.6},\"dispatchMs\":{:.6},\"metadataWaitMs\":{:.6},\"compareMs\":{:.6},\"gpuCopyPixels\":4096}}",
                    if index == 4 { "" } else { "," },
                    acquired - begin,
                    imported - acquired,
                    timing.dispatch_ms,
                    timing.metadata_wait_ms,
                    timing.compare_ms
                );
            }
            self.finish(std::mem::replace(&mut same, fresh));
        }
        self.finish(same);
        patch
    }

    /// A resize must start a new generation while the held frame stays intact.
    fn resize_held(&self, held: LeaseFrame, patch: u32) {
        let display = XDisplay::open();
        assert!(display.is_some(), "display");
        let display = display.expect("checked above");
        display.set_screen_size(1365, 767, 361, 203);
        display.sync();
        self.painter.paint(BACKGROUND, 0, 0, 1365, 767);
        let mut fresh = self.connection.acquire(STATUS_OK);
        assert!(fresh.wire.width == 1365 && fresh.wire.height == 767);
        assert!(fresh.wire.generation > held.wire.generation);
        assert!(fresh.wire.copied_pixels == 1365 * 767);
        self.gpu.import(&mut fresh);
        self.pixels(&held, patch); // Old generation must remain immutable.
        self.pixels(&fresh, BACKGROUND);
        self.finish(held);
        self.finish(fresh);
    }
}

/// Disconnect with an outstanding export; next owner gets a fresh pool.
fn disconnect_recovery(connection: LeaseConnection, gpu: &LeaseGpu) {
    let mut abandoned = connection.acquire(STATUS_OK);
    gpu.import(&mut abandoned);
    lease_pixels(gpu.gl(), &abandoned, BACKGROUND, BACKGROUND);
    drop(connection);
    let connection = LeaseConnection::connect();
    let mut recovered = connection.acquire(STATUS_OK);
    assert!(recovered.wire.copied_pixels == 1365 * 767);
    gpu.import(&mut recovered);
    lease_pixels(gpu.gl(), &recovered, BACKGROUND, BACKGROUND);
    lease_pixels(gpu.gl(), &abandoned, BACKGROUND, BACKGROUND);
    gpu.destroy(&mut abandoned);
    gpu.destroy(&mut recovered);
    connection.release(&mut recovered);
}

fn main() {
    bpane_gpu_clients::process::restore_default_sigpipe();
    let connection = LeaseConnection::connect();
    let screen = connection
        .screen()
        .map(|screen| (screen.width_in_pixels(), screen.height_in_pixels()));
    assert!(screen == Some((1280, 720)));
    connection.request(OP_QUERY, None, 16);
    let painter = RootPainter::create(connection.xcb()).expect("screen checked above");
    let gpu = LeaseGpu::open();
    let probe = Probe {
        connection: &connection,
        painter,
        gpu: &gpu,
    };
    let (second, cold_ms) = probe.protocol();
    let patch = probe.steady_state(second, cold_ms);
    scroll::lease_scroll_checks(&probe);
    probe.painter.paint(BACKGROUND, 0, 0, 1280, 720);
    probe.painter.paint(patch, 4, 8, 24, 24);
    let held = probe.acquire_imported();
    probe.pixels(&held, patch);
    probe.resize_held(held, patch);
    // The painter's GC stays allocated, as in C; its borrow ends here.
    disconnect_recovery(connection, &gpu);
    drop(gpu);
    println!(
        "],\"pixelErrors\":0,\"negativeRequests\":\"passed\",\"backpressure\":\"passed\",\"immutableLease\":\"passed\",\"resize\":\"passed\",\"disconnect\":\"passed\",\"scrollFrames\":12,\"scrollConsistency\":\"passed\"}}"
    );
}
