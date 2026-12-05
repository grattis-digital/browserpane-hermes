// SPDX-License-Identifier: AGPL-3.0-only
//! Frame-lease client: acquisition, GLES import and exact comparison.

mod client;
mod diff;
mod gpu;
mod import;

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

pub use client::LeaseConnection;
pub use diff::{DiffTiming, REFERENCE_SOURCE, lease_diff, mask_words};
pub use gpu::LeaseGpu;
pub use import::{lease_pixels, read_frame_rgba, rgb_at};

use crate::gles::EglImageHandle;
use crate::lease_wire::LeaseReply;

/// GLES objects created by [`LeaseGpu::import`] for one frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlImport {
    pub image: EglImageHandle,
    pub texture: u32,
    pub framebuffer: u32,
}

/// One acquired snapshot: its wire description, the received descriptors
/// (plane DMA-BUFs followed by the producer `sync_file`) and optional GLES import.
pub struct LeaseFrame {
    /// Reply that described this frame; also the release token.
    pub wire: LeaseReply,
    descriptors: [Option<OwnedFd>; 5],
    gl: Option<GlImport>,
}

impl LeaseFrame {
    fn new(wire: LeaseReply, received: Vec<OwnedFd>) -> Self {
        let mut descriptors = [const { None }; 5];
        for (slot, fd) in descriptors.iter_mut().zip(received) {
            *slot = Some(fd);
        }
        Self {
            wire,
            descriptors,
            gl: None,
        }
    }

    /// A descriptor still owned by the frame: planes first, then the fence.
    pub fn descriptor(&self, index: usize) -> Option<BorrowedFd<'_>> {
        self.descriptors.get(index)?.as_ref().map(OwnedFd::as_fd)
    }

    fn take_descriptor(&mut self, index: usize) -> Option<OwnedFd> {
        self.descriptors.get_mut(index)?.take()
    }

    fn close_descriptors(&mut self) {
        self.descriptors = [const { None }; 5];
    }

    /// Texture name of the GLES import.
    ///
    /// # Panics
    ///
    /// Panics if the frame was not imported with [`LeaseGpu::import`].
    pub fn texture(&self) -> u32 {
        self.gl.expect("frame imported into GLES").texture
    }

    /// Framebuffer name of the GLES import.
    ///
    /// # Panics
    ///
    /// Panics if the frame was not imported with [`LeaseGpu::import`].
    pub fn framebuffer(&self) -> u32 {
        self.gl.expect("frame imported into GLES").framebuffer
    }
}
