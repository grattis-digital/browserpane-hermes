// SPDX-License-Identifier: AGPL-3.0-only
//! `bcm2835-codec` H.264 encoder setup. The raw NV12 input buffer is exported
//! with `VIDIOC_EXPBUF` as a DMA-BUF and is never mapped into this process.

use std::ffi::{CStr, c_void};
use std::fs::OpenOptions;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::ptr::NonNull;

use super::v4l2::{self, Argument};
use super::{VIDEO_CAPTURE_BUFFERS, VIDEO_MAX_BYTES, VideoRect, rect_valid};

const RAW_LIMIT: u32 = 4 * 1024 * 1024;

pub(super) fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// `Err(errno)` unless `ok`; captured before any cleanup can change errno.
fn step(ok: bool) -> Result<(), i32> {
    if ok { Ok(()) } else { Err(errno()) }
}

/// One mapped compressed-output buffer.
pub(super) struct Mapping {
    pointer: NonNull<c_void>,
    length: usize,
}

impl Mapping {
    fn map(fd: BorrowedFd<'_>, length: usize, offset: u32) -> Option<Self> {
        let protection = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: a fresh shared mapping of a driver buffer at a kernel-chosen
        // address; it aliases no Rust object.
        let pointer = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                protection,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                libc::off_t::from(offset),
            )
        };
        if pointer == libc::MAP_FAILED {
            return None;
        }
        NonNull::new(pointer).map(|pointer| Self { pointer, length })
    }

    pub(super) fn len(&self) -> usize {
        self.length
    }

    /// Bytes of a dequeued buffer; the driver does not write it until requeued.
    pub(super) fn bytes(&self, offset: usize, count: usize) -> &[u8] {
        assert!(offset <= self.length && count <= self.length - offset);
        // SAFETY: the mapping is live and readable for `length` bytes and the
        // range was just checked.
        unsafe { std::slice::from_raw_parts(self.pointer.as_ptr().cast::<u8>().add(offset), count) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: `pointer`/`length` are exactly what mmap returned.
        unsafe { libc::munmap(self.pointer.as_ptr(), self.length) };
    }
}

/// An open, streaming encoder for one fixed frame size.
pub struct VideoCodec {
    pub(super) fd: OwnedFd,
    dma_fd: Option<OwnedFd>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub rows: u32,
    pub input_bytes: u32,
    pub(super) allocation_bytes: u32,
    pub(super) compressed: Vec<Mapping>,
    output_on: bool,
    capture_on: bool,
    pub(super) access_unit: Vec<u8>,
}

impl VideoCodec {
    /// Opens and starts the encoder, or reports why hardware video is unavailable.
    pub fn open(path: &str, w: u32, h: u32) -> Option<Self> {
        if !rect_valid(VideoRect { x: 0, y: 0, w, h }, w, h) || w == 0 {
            return None;
        }
        let mut stage = "open";
        match Self::setup(path, w, h, &mut stage) {
            Ok(codec) => Some(codec),
            Err(error) => {
                eprintln!(
                    "GPU video: hardware setup unavailable at {stage} (errno={error}); retaining lossless tiles"
                );
                None
            }
        }
    }

    fn setup(path: &str, w: u32, h: u32, stage: &mut &'static str) -> Result<Self, i32> {
        let device = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path);
        let device = device.map_err(|error| error.raw_os_error().unwrap_or(0))?;
        let mut codec = Self {
            fd: device.into(),
            dma_fd: None,
            width: w,
            height: h,
            stride: 0,
            rows: 0,
            input_bytes: 0,
            allocation_bytes: 0,
            compressed: Vec::new(),
            output_on: false,
            capture_on: false,
            access_unit: Vec::with_capacity(VIDEO_MAX_BYTES),
        };
        *stage = "capabilities";
        let mut cap = v4l2::Capability::zeroed();
        // SAFETY: QUERYCAP fills a `v4l2_capability`.
        step(unsafe { v4l2::ioctl(codec.fd.as_fd(), v4l2::VIDIOC_QUERYCAP, &mut cap) })?;
        let driver = CStr::from_bytes_until_nul(&cap.driver).map(CStr::to_bytes);
        let needed = v4l2::CAP_VIDEO_M2M_MPLANE | v4l2::CAP_STREAMING;
        step(driver == Ok(b"bcm2835-codec") && cap.device_caps & needed == needed)?;
        *stage = "formats";
        step(codec.format(v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE, v4l2::PIX_FMT_H264))?;
        step(codec.format(v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE, v4l2::PIX_FMT_NV12))?;
        let bitrate = (w * h * 5).clamp(1_000_000, 8_000_000).div_ceil(25_000) * 25_000;
        *stage = "controls";
        let controls = [
            (v4l2::CID_MPEG_VIDEO_BITRATE, bitrate as i32),
            (
                v4l2::CID_MPEG_VIDEO_H264_PROFILE,
                v4l2::MPEG_VIDEO_H264_PROFILE_BASELINE,
            ),
            (
                v4l2::CID_MPEG_VIDEO_H264_LEVEL,
                v4l2::MPEG_VIDEO_H264_LEVEL_4_2,
            ),
            (v4l2::CID_MPEG_VIDEO_H264_I_PERIOD, 30),
            (v4l2::CID_MPEG_VIDEO_REPEAT_SEQ_HEADER, 1),
        ];
        for (id, value) in controls {
            let mut control = v4l2::Control { id, value };
            // SAFETY: S_CTRL reads and writes a `v4l2_control`.
            step(unsafe { v4l2::ioctl(codec.fd.as_fd(), v4l2::VIDIOC_S_CTRL, &mut control) })?;
        }
        *stage = "rate/buffers";
        let mut rate = v4l2::StreamParm::zeroed();
        (rate.kind, rate.numerator, rate.denominator) = (v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE, 1, 30);
        // SAFETY: S_PARM reads and writes a `v4l2_streamparm`.
        step(unsafe { v4l2::ioctl(codec.fd.as_fd(), v4l2::VIDIOC_S_PARM, &mut rate) })?;
        step(codec.buffers(v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE))?;
        step(codec.buffers(v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE))?;
        *stage = "streamon";
        step(codec.stream(v4l2::VIDIOC_STREAMON, v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE))?;
        codec.capture_on = true;
        step(codec.stream(v4l2::VIDIOC_STREAMON, v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE))?;
        codec.output_on = true;
        eprintln!(
            "GPU video: bcm2835-codec NV12 {w}x{h} stride={} DMA-BUF export, no raw CPU mapping",
            codec.stride
        );
        Ok(codec)
    }

    fn stream(&self, request: std::ffi::c_ulong, kind: u32) -> bool {
        let mut kind = kind as i32;
        // SAFETY: STREAMON/STREAMOFF read one `int` buffer type.
        unsafe { v4l2::ioctl(self.fd.as_fd(), request, &mut kind) }
    }

    fn format(&mut self, kind: u32, fourcc: u32) -> bool {
        let mut f = v4l2::Format::zeroed();
        f.kind = kind;
        (f.pix_mp.width, f.pix_mp.height, f.pix_mp.pixelformat) = (self.width, self.height, fourcc);
        (f.pix_mp.field, f.pix_mp.num_planes) = (v4l2::FIELD_NONE, 1);
        (f.pix_mp.colorspace, f.pix_mp.ycbcr_enc) = (v4l2::COLORSPACE_REC709, v4l2::YCBCR_ENC_709);
        (f.pix_mp.quantization, f.pix_mp.xfer_func) =
            (v4l2::QUANTIZATION_LIM_RANGE, v4l2::XFER_FUNC_709);
        if fourcc == v4l2::PIX_FMT_NV12 {
            f.pix_mp.plane_fmt[0].bytesperline = (self.width + 31) & !31;
        }
        // SAFETY: S_FMT reads and writes a `v4l2_format`.
        let accepted = unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_S_FMT, &mut f) };
        let error = errno();
        let (width, height, format, planes) = (
            f.pix_mp.width,
            f.pix_mp.height,
            f.pix_mp.pixelformat,
            f.pix_mp.num_planes,
        );
        eprintln!(
            "GPU video format type={kind} requested={}x{} returned={width}x{height} fourcc={format:08x} planes={planes} result={} errno={error}",
            self.width,
            self.height,
            if accepted { 0 } else { -1 }
        );
        if !accepted
            || format != fourcc
            || planes != 1
            || width != self.width
            || height != self.height
        {
            return false;
        }
        if kind == v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE {
            let plane = f.pix_mp.plane_fmt[0];
            self.stride = plane.bytesperline;
            // This video encoder accepts even heights; 16-row alignment is a
            // decoder/image-encoder rule, not the NV12 chroma-plane offset here.
            self.rows = height;
            self.input_bytes = plane.sizeimage;
            let (stride, rows, bytes) = (self.stride, self.rows, self.input_bytes);
            eprintln!("GPU video NV12 layout stride={stride} rows={rows} sizeimage={bytes}");
            let needed = stride.wrapping_mul(rows).wrapping_mul(3) / 2;
            if stride < self.width
                || stride > 2048
                || stride % 4 != 0
                || bytes < needed
                || bytes > RAW_LIMIT
            {
                return false;
            }
        }
        true
    }

    fn buffers(&mut self, kind: u32) -> bool {
        let mut request = v4l2::RequestBuffers::zeroed();
        (request.kind, request.memory, request.count) = (kind, v4l2::MEMORY_MMAP, 2);
        // SAFETY: REQBUFS reads and writes a `v4l2_requestbuffers`.
        let granted = unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_REQBUFS, &mut request) };
        if !granted || request.count == 0 || request.count > VIDEO_CAPTURE_BUFFERS {
            return false;
        }
        for index in 0..request.count {
            let mut plane = v4l2::Plane::zeroed();
            let mut buffer = v4l2::Buffer::zeroed();
            (buffer.kind, buffer.memory, buffer.index, buffer.length) =
                (kind, v4l2::MEMORY_MMAP, index, 1);
            buffer.planes = &raw mut plane;
            // SAFETY: QUERYBUF fills the buffer and its one plane, which
            // `buffer.planes` points to for the duration of the call.
            let known = unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_QUERYBUF, &mut buffer) };
            if !known || buffer.length != 1 {
                return false;
            }
            if kind == v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE {
                if index == 0 && !self.export_input(plane.length) {
                    return false;
                }
                continue; // Exactly one raw frame in flight; never CPU-map it.
            }
            if plane.length == 0 || plane.length as usize > VIDEO_MAX_BYTES {
                return false;
            }
            let Some(mapping) =
                Mapping::map(self.fd.as_fd(), plane.length as usize, plane.mem_offset)
            else {
                return false;
            };
            self.compressed.push(mapping);
            // SAFETY: QBUF reads the buffer and the plane it still points to.
            if !unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_QBUF, &mut buffer) } {
                return false;
            }
        }
        true
    }

    fn export_input(&mut self, length: u32) -> bool {
        let mut export = v4l2::ExportBuffer::zeroed();
        export.kind = v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE;
        export.flags = (libc::O_RDWR | libc::O_CLOEXEC) as u32;
        if length < self.input_bytes || length > RAW_LIMIT {
            return false;
        }
        // SAFETY: EXPBUF reads and writes a `v4l2_exportbuffer`.
        if !unsafe { v4l2::ioctl(self.fd.as_fd(), v4l2::VIDIOC_EXPBUF, &mut export) } {
            return false;
        }
        // SAFETY: a successful EXPBUF returns a new descriptor owned by the caller.
        self.dma_fd = Some(unsafe { OwnedFd::from_raw_fd(export.fd) });
        self.allocation_bytes = length;
        true
    }

    /// The exported DMA-BUF backing the raw NV12 input buffer.
    pub fn dma_fd(&self) -> Option<BorrowedFd<'_>> {
        self.dma_fd.as_ref().map(AsFd::as_fd)
    }

    /// The access unit produced by the last successful encode.
    pub fn access_unit(&self) -> &[u8] {
        &self.access_unit
    }
}

impl Drop for VideoCodec {
    fn drop(&mut self) {
        if self.output_on {
            self.stream(v4l2::VIDIOC_STREAMOFF, v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE);
        }
        if self.capture_on {
            self.stream(v4l2::VIDIOC_STREAMOFF, v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE);
        }
        // Unmap, then close the DMA-BUF, then the device (dropped last).
        self.compressed.clear();
        self.dma_fd = None;
    }
}
