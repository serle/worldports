//! `io_uring` zero-copy receive's registration: `IORING_REGISTER_ZCRX_IFQ` of an interface queue,
//! its area and its refill ring, and what the kernel answers.

use core::{ffi::c_uint, ptr::NonNull};
use std::{
    io,
    os::fd::{BorrowedFd, RawFd},
};

use super::uring::register;

/// `IORING_REGISTER_ZCRX_IFQ`.
const IORING_REGISTER_ZCRX_IFQ: c_uint = 32;
/// `IORING_ZCRX_AREA_DMABUF`: the area is a dma-buf, named by its descriptor.
const AREA_DMABUF: u32 = 1;
/// `IORING_MEM_REGION_TYPE_USER`: the refill ring is the caller's memory.
const REGION_TYPE_USER: u32 = 1;

/// The memory the card writes payloads into.
#[derive(Clone, Copy, Debug)]
pub enum ZcrxAreaRequest {
    /// `len` bytes of the caller's page-aligned memory at `addr`.
    Memory {
        /// The area's first byte.
        addr: NonNull<u8>,
        /// Its length.
        len: usize,
    },
    /// `len` bytes of the dma-buf open as `fd`.
    DmaBuf {
        /// The dma-buf's descriptor, open for the call.
        fd: RawFd,
        /// The bytes of it the area spans.
        len: u64,
    },
}

/// One `IORING_REGISTER_ZCRX_IFQ`: receive queue `rxq` of interface `ifindex`, its area, and a
/// refill ring of `entries` (a power of two) in the `refill_len` bytes at `refill`.
#[derive(Clone, Copy, Debug)]
pub struct ZcrxRequest {
    /// The interface.
    pub ifindex: u32,
    /// The receive queue.
    pub rxq: u32,
    /// The refill ring's entries.
    pub entries: u32,
    /// The area.
    pub area: ZcrxAreaRequest,
    /// The refill ring's memory, page-aligned.
    pub refill: NonNull<u8>,
    /// Its length, a whole number of pages.
    pub refill_len: usize,
}

/// What the kernel answers a zero-copy receive registration: the queue's id, the refill ring's
/// entries and the offsets of its words in its memory, and the token a refill entry carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZcrxRegistered {
    /// The registration's id (`zcrx_id`), which a receive names.
    pub id: u32,
    /// The refill ring's entries.
    pub entries: u32,
    /// The refill ring's head word's offset.
    pub head: u32,
    /// Its tail word's offset.
    pub tail: u32,
    /// Its entries' offset.
    pub rqes: u32,
    /// The area's token, or'd into each refill entry's offset (`rq_area_token`).
    pub area_token: u64,
}

/// The kernel's `struct io_uring_zcrx_offsets`.
#[repr(C)]
#[derive(Default)]
struct Offsets {
    head: u32,
    tail: u32,
    rqes: u32,
    resv2: u32,
    resv: [u64; 2],
}

/// The kernel's `struct io_uring_zcrx_area_reg`.
#[repr(C)]
#[derive(Default)]
struct AreaReg {
    addr: u64,
    len: u64,
    rq_area_token: u64,
    flags: u32,
    dmabuf_fd: u32,
    resv2: [u64; 2],
}

/// The kernel's `struct io_uring_region_desc`.
#[repr(C)]
#[derive(Default)]
struct RegionDesc {
    user_addr: u64,
    size: u64,
    flags: u32,
    id: u32,
    mmap_offset: u64,
    resv: [u64; 4],
}

/// The kernel's `struct io_uring_zcrx_ifq_reg`.
#[repr(C)]
#[derive(Default)]
struct IfqReg {
    if_idx: u32,
    if_rxq: u32,
    rq_entries: u32,
    flags: u32,
    area_ptr: u64,
    region_ptr: u64,
    offsets: Offsets,
    zcrx_id: u32,
    rx_buf_len: u32,
    resv: [u64; 3],
}

const _: () = assert!(size_of::<IfqReg>() == 96 && size_of::<AreaReg>() == 48 && size_of::<RegionDesc>() == 64, "the kernel's zcrx structures");

/// `io_uring_register(2)` of `IORING_REGISTER_ZCRX_IFQ` for `req`.
///
/// # Safety
///
/// The area and the refill ring stay mapped until the ring is closed; the card may write any of
/// the area the program has not been lent, and the kernel writes the refill ring's head, so no
/// Rust reference points into either but through the ring's own books.
pub(crate) unsafe fn io_uring_register_zcrx(ring: BorrowedFd<'_>, req: ZcrxRequest) -> io::Result<ZcrxRegistered> {
    let mut area = match req.area {
        ZcrxAreaRequest::Memory { addr, len } => AreaReg {
            addr: addr.as_ptr().addr() as u64,
            len: len as u64,
            ..AreaReg::default()
        },
        ZcrxAreaRequest::DmaBuf { fd, len } => AreaReg {
            len,
            flags: AREA_DMABUF,
            dmabuf_fd: fd.cast_unsigned(),
            ..AreaReg::default()
        },
    };
    let region = RegionDesc {
        user_addr: req.refill.as_ptr().addr() as u64,
        size: req.refill_len as u64,
        flags: REGION_TYPE_USER,
        ..RegionDesc::default()
    };
    let mut reg = IfqReg {
        if_idx: req.ifindex,
        if_rxq: req.rxq,
        rq_entries: req.entries,
        area_ptr: (&raw mut area).addr() as u64,
        region_ptr: (&raw const region).addr() as u64,
        ..IfqReg::default()
    };
    // SAFETY: `reg` is a live `io_uring_zcrx_ifq_reg` naming the live `area` and `region`, which
    // the kernel reads and writes for the call only; the memory they name is the caller's to hand
    // over (this function's contract).
    unsafe { register(ring, IORING_REGISTER_ZCRX_IFQ, (&raw mut reg).cast_const().cast(), 1) }?;
    Ok(ZcrxRegistered {
        id: reg.zcrx_id,
        entries: reg.rq_entries,
        head: reg.offsets.head,
        tail: reg.offsets.tail,
        rqes: reg.offsets.rqes,
        area_token: area.rq_area_token,
    })
}
