// SPDX-License-Identifier: AGPL-3.0-only
//! The part of the V4L2 multi-planar memory-to-memory uapi the encoder uses
//! (`linux/videodev2.h`, 64-bit little-endian Linux).
//!
//! Layouts are pinned by the size and offset assertions below; the request
//! numbers are the `VIDIOC_*` values those sizes encode (for example
//! `VIDIOC_EXPBUF` exports the raw input buffer as a DMA-BUF).

use std::ffi::{c_int, c_ulong};
use std::mem::{offset_of, size_of};
use std::os::fd::{AsRawFd, BorrowedFd};

pub(super) const BUF_TYPE_VIDEO_CAPTURE_MPLANE: u32 = 9;
pub(super) const BUF_TYPE_VIDEO_OUTPUT_MPLANE: u32 = 10;
pub(super) const PIX_FMT_H264: u32 = 0x3436_3248;
pub(super) const PIX_FMT_NV12: u32 = 0x3231_564e;
pub(super) const FIELD_NONE: u32 = 1;
pub(super) const COLORSPACE_REC709: u32 = 3;
pub(super) const YCBCR_ENC_709: u8 = 2;
pub(super) const QUANTIZATION_LIM_RANGE: u8 = 2;
pub(super) const XFER_FUNC_709: u8 = 1;
pub(super) const MEMORY_MMAP: u32 = 1;
pub(super) const CAP_VIDEO_M2M_MPLANE: u32 = 0x4000;
pub(super) const CAP_STREAMING: u32 = 0x0400_0000;
pub(super) const BUF_FLAG_ERROR: u32 = 0x40;
pub(super) const CID_MPEG_VIDEO_BITRATE: u32 = 0x0099_09cf;
pub(super) const CID_MPEG_VIDEO_REPEAT_SEQ_HEADER: u32 = 0x0099_09e2;
pub(super) const CID_MPEG_VIDEO_H264_I_PERIOD: u32 = 0x0099_0a66;
pub(super) const CID_MPEG_VIDEO_H264_LEVEL: u32 = 0x0099_0a67;
pub(super) const CID_MPEG_VIDEO_H264_PROFILE: u32 = 0x0099_0a6b;
pub(super) const MPEG_VIDEO_H264_PROFILE_BASELINE: i32 = 0;
pub(super) const MPEG_VIDEO_H264_LEVEL_4_2: i32 = 13;

pub(super) const VIDIOC_QUERYCAP: c_ulong = 0x8068_5600;
pub(super) const VIDIOC_S_FMT: c_ulong = 0xc0d0_5605;
pub(super) const VIDIOC_REQBUFS: c_ulong = 0xc014_5608;
pub(super) const VIDIOC_QUERYBUF: c_ulong = 0xc058_5609;
pub(super) const VIDIOC_QBUF: c_ulong = 0xc058_560f;
pub(super) const VIDIOC_EXPBUF: c_ulong = 0xc040_5610;
pub(super) const VIDIOC_DQBUF: c_ulong = 0xc058_5611;
pub(super) const VIDIOC_STREAMON: c_ulong = 0x4004_5612;
pub(super) const VIDIOC_STREAMOFF: c_ulong = 0x4004_5613;
pub(super) const VIDIOC_S_PARM: c_ulong = 0xc0cc_5616;
pub(super) const VIDIOC_S_CTRL: c_ulong = 0xc008_561c;

/// Marker for the argument structs below.
///
/// # Safety
///
/// Implementors are `repr(C)` plain data for which all-zero bytes are valid.
pub(super) unsafe trait Argument: Sized {
    /// The all-zero value, as C's `= {0}`.
    fn zeroed() -> Self {
        // SAFETY: guaranteed by the trait contract.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
pub(super) struct Control {
    pub id: u32,
    pub value: i32,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub(super) struct PlanePixFormat {
    pub sizeimage: u32,
    pub bytesperline: u32,
    pub reserved: [u16; 6],
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub(super) struct PixFormatMplane {
    pub width: u32,
    pub height: u32,
    pub pixelformat: u32,
    pub field: u32,
    pub colorspace: u32,
    pub plane_fmt: [PlanePixFormat; 8],
    pub num_planes: u8,
    pub flags: u8,
    pub ycbcr_enc: u8,
    pub quantization: u8,
    pub xfer_func: u8,
    pub reserved: [u8; 7],
}

/// `struct v4l2_format` with the `pix_mp` member of its union.
#[repr(C)]
pub(super) struct Format {
    pub kind: u32,
    pub union_alignment: u32,
    pub pix_mp: PixFormatMplane,
    pub union_rest: [u8; 8],
}

#[repr(C)]
pub(super) struct RequestBuffers {
    pub count: u32,
    pub kind: u32,
    pub memory: u32,
    pub capabilities: u32,
    pub flags: u8,
    pub reserved: [u8; 3],
}

/// `struct v4l2_plane`; its union `m` holds `mem_offset` for MMAP buffers.
#[repr(C, align(8))]
pub(super) struct Plane {
    pub bytesused: u32,
    pub length: u32,
    pub mem_offset: u32,
    pub union_rest: u32,
    pub data_offset: u32,
    pub reserved: [u32; 11],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Timecode {
    pub kind: u32,
    pub flags: u32,
    pub frames: u8,
    pub seconds: u8,
    pub minutes: u8,
    pub hours: u8,
    pub userbits: [u8; 4],
}

/// `struct v4l2_buffer` with the `planes` member of its union.
#[repr(C)]
pub(super) struct Buffer {
    pub index: u32,
    pub kind: u32,
    pub bytesused: u32,
    pub flags: u32,
    pub field: u32,
    pub timestamp: libc::timeval,
    pub timecode: Timecode,
    pub sequence: u32,
    pub memory: u32,
    pub planes: *mut Plane,
    pub length: u32,
    pub reserved2: u32,
    pub request_fd: i32,
}

#[repr(C)]
pub(super) struct ExportBuffer {
    pub kind: u32,
    pub index: u32,
    pub plane: u32,
    pub flags: u32,
    pub fd: i32,
    pub reserved: [u32; 11],
}

#[repr(C)]
pub(super) struct Capability {
    pub driver: [u8; 16],
    pub card: [u8; 32],
    pub bus_info: [u8; 32],
    pub version: u32,
    pub capabilities: u32,
    pub device_caps: u32,
    pub reserved: [u32; 3],
}

/// `struct v4l2_streamparm` with the `output` member of its union.
#[repr(C)]
pub(super) struct StreamParm {
    pub kind: u32,
    pub capability: u32,
    pub outputmode: u32,
    pub numerator: u32,
    pub denominator: u32,
    pub extendedmode: u32,
    pub writebuffers: u32,
    pub reserved: [u32; 4],
    pub union_rest: [u8; 160],
}

// SAFETY: every struct here is `repr(C)` integers, arrays of integers and at
// most one raw pointer; all-zero bytes are a valid value of each.
unsafe impl Argument for Control {}
// SAFETY: see above.
unsafe impl Argument for Format {}
// SAFETY: see above.
unsafe impl Argument for RequestBuffers {}
// SAFETY: see above.
unsafe impl Argument for Plane {}
// SAFETY: see above.
unsafe impl Argument for Buffer {}
// SAFETY: see above.
unsafe impl Argument for ExportBuffer {}
// SAFETY: see above.
unsafe impl Argument for Capability {}
// SAFETY: see above.
unsafe impl Argument for StreamParm {}

const _: () = {
    assert!(size_of::<c_ulong>() == 8 && cfg!(target_endian = "little"));
    assert!(size_of::<Control>() == 8);
    assert!(size_of::<PlanePixFormat>() == 20);
    assert!(size_of::<PixFormatMplane>() == 192);
    assert!(offset_of!(PixFormatMplane, plane_fmt) == 20);
    assert!(offset_of!(PixFormatMplane, num_planes) == 180);
    assert!(offset_of!(PixFormatMplane, xfer_func) == 184);
    assert!(size_of::<Format>() == 208 && offset_of!(Format, pix_mp) == 8);
    assert!(size_of::<RequestBuffers>() == 20);
    assert!(size_of::<Plane>() == 64);
    assert!(offset_of!(Plane, mem_offset) == 8 && offset_of!(Plane, data_offset) == 16);
    assert!(size_of::<Timecode>() == 16);
    assert!(size_of::<Buffer>() == 88);
    assert!(offset_of!(Buffer, timestamp) == 24 && offset_of!(Buffer, timecode) == 40);
    assert!(offset_of!(Buffer, sequence) == 56 && offset_of!(Buffer, memory) == 60);
    assert!(offset_of!(Buffer, planes) == 64 && offset_of!(Buffer, length) == 72);
    assert!(size_of::<ExportBuffer>() == 64 && offset_of!(ExportBuffer, fd) == 16);
    assert!(size_of::<Capability>() == 104 && offset_of!(Capability, device_caps) == 88);
    assert!(size_of::<StreamParm>() == 204 && offset_of!(StreamParm, numerator) == 12);
    // `_IOC` encodes the argument size in bits 16..30 of each request.
    assert!((VIDIOC_QUERYCAP >> 16) & 0x3fff == size_of::<Capability>() as c_ulong);
    assert!((VIDIOC_S_FMT >> 16) & 0x3fff == size_of::<Format>() as c_ulong);
    assert!((VIDIOC_REQBUFS >> 16) & 0x3fff == size_of::<RequestBuffers>() as c_ulong);
    assert!((VIDIOC_QBUF >> 16) & 0x3fff == size_of::<Buffer>() as c_ulong);
    assert!((VIDIOC_EXPBUF >> 16) & 0x3fff == size_of::<ExportBuffer>() as c_ulong);
    assert!((VIDIOC_S_PARM >> 16) & 0x3fff == size_of::<StreamParm>() as c_ulong);
    assert!((VIDIOC_S_CTRL >> 16) & 0x3fff == size_of::<Control>() as c_ulong);
    assert!((VIDIOC_STREAMON >> 16) & 0x3fff == size_of::<c_int>() as c_ulong);
};

/// Issues one V4L2 request; `true` on success (errno is left for the caller).
///
/// # Safety
///
/// `request` must be a `VIDIOC_*` number whose argument type is exactly `T`,
/// and every pointer inside `argument` must be valid for that request.
pub(super) unsafe fn ioctl<T>(fd: BorrowedFd<'_>, request: c_ulong, argument: &mut T) -> bool {
    // SAFETY: `fd` is open and `argument` is a live exclusive `T`, which the
    // caller guarantees is what the kernel reads and writes for `request`.
    unsafe {
        libc::ioctl(
            fd.as_raw_fd(),
            request as libc::Ioctl,
            std::ptr::from_mut(argument),
        ) == 0
    }
}
