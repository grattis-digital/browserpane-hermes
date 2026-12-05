// SPDX-License-Identifier: AGPL-3.0-only
//! Synthetic core-protocol drawing on the root window of a disposable display.

use xcb::x;

/// A graphics context on the first screen's root window.
///
/// Requests are queued like the C `xcb_*` calls: nothing is flushed until the
/// connection waits for a reply or [`RootPainter::flush`] is called.
pub struct RootPainter<'c> {
    connection: &'c xcb::Connection,
    root: x::Window,
    gc: x::Gcontext,
    size: (u16, u16),
}

impl<'c> RootPainter<'c> {
    /// Creates a default GC on the first screen; `None` without a screen.
    pub fn create(connection: &'c xcb::Connection) -> Option<Self> {
        let screen = connection.get_setup().roots().next()?;
        let (root, size) = (
            screen.root(),
            (screen.width_in_pixels(), screen.height_in_pixels()),
        );
        let gc: x::Gcontext = connection.generate_id();
        connection.send_request(&x::CreateGc {
            cid: gc,
            drawable: x::Drawable::Window(root),
            value_list: &[],
        });
        Some(Self {
            connection,
            root,
            gc,
            size,
        })
    }

    /// Screen size in pixels as announced in the connection setup.
    pub fn setup_size(&self) -> (u16, u16) {
        self.size
    }

    /// Fills a rectangle with a `0xRRGGBB` pixel value.
    pub fn paint(&self, color: u32, x: u32, y: u32, width: u32, height: u32) {
        self.connection.send_request(&x::ChangeGc {
            gc: self.gc,
            value_list: &[x::Gc::Foreground(color)],
        });
        self.connection.send_request(&x::PolyFillRectangle {
            drawable: x::Drawable::Window(self.root),
            gc: self.gc,
            rectangles: &[x::Rectangle {
                x: x as i16,
                y: y as i16,
                width: width as u16,
                height: height as u16,
            }],
        });
    }

    /// Copies a root-window area onto itself.
    pub fn copy_area(&self, source: (i16, i16), destination: (i16, i16), width: u16, height: u16) {
        self.connection.send_request(&x::CopyArea {
            src_drawable: x::Drawable::Window(self.root),
            dst_drawable: x::Drawable::Window(self.root),
            gc: self.gc,
            src_x: source.0,
            src_y: source.1,
            dst_x: destination.0,
            dst_y: destination.1,
            width,
            height,
        });
    }

    /// Frees the GC explicitly (it is otherwise released with the connection).
    pub fn free(self) {
        self.connection.send_request(&x::FreeGc { gc: self.gc });
    }

    /// Flushes queued requests; returns `false` on a broken connection.
    pub fn flush(&self) -> bool {
        self.connection.flush().is_ok()
    }
}
