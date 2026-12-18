//! The XDP program that steers a queue's frames to an `AF_XDP` socket: five instructions and
//! an `XSKMAP`, loaded and attached with the `bpf` system call.

use std::{
    ffi::{c_int, c_long},
    io,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
};

/// One command of `bpf(2)` with `attr`, 120 bytes of the kernel's union.
fn bpf(cmd: c_int, attr: &mut [u64; 15]) -> io::Result<c_long> {
    // SAFETY: `attr` is live and writable for the length passed; each caller fills the fields
    // its command reads, and the pointers in them are live for the call.
    let answered = unsafe { libc::syscall(libc::SYS_bpf, cmd, attr.as_mut_ptr(), size_of_val(attr)) };
    if answered < 0 { Err(io::Error::last_os_error()) } else { Ok(answered) }
}

/// The descriptor a `bpf` command answered.
fn bpf_fd(cmd: c_int, attr: &mut [u64; 15]) -> io::Result<OwnedFd> {
    let fd = c_int::try_from(bpf(cmd, attr)?).expect("a descriptor");
    // SAFETY: the command's answer: a new descriptor nobody else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Two `u32` fields of the kernel's union as one of its 64-bit words (little-endian).
const fn pair(low: u32, high: u32) -> u64 {
    low as u64 | (high as u64) << 32
}

/// One eBPF instruction: its code, registers (`src << 4 | dst`), offset and immediate.
const fn insn(code: u8, regs: u8, off: i16, imm: i32) -> u64 {
    code as u64 | (regs as u64) << 8 | (off.cast_unsigned() as u64) << 16 | (imm.cast_unsigned() as u64) << 32
}

/// How the program is attached to the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attach {
    /// By the kernel's stack, after the driver made a packet of the frame (`XDP_FLAGS_SKB_MODE`):
    /// every driver has it, and no socket on it is zero-copy.
    Generic,
    /// By the driver itself (`XDP_FLAGS_DRV_MODE`), which a zero-copy socket needs.
    Native,
}

/// A steering program attached to an interface, with its map from queue to socket. It lasts
/// while the value does.
#[derive(Debug)]
pub(crate) struct Steering {
    map: OwnedFd,
    _link: OwnedFd,
}

impl Steering {
    /// Attaches to the interface `ifindex` a program that redirects each frame to the socket in
    /// the map entry of the queue it arrived on, and passes the frame on where there is none.
    pub(crate) fn attach(ifindex: u32, attach: Attach) -> io::Result<Self> {
        const MAP_CREATE: c_int = 0;
        const PROG_LOAD: c_int = 5;
        const LINK_CREATE: c_int = 28;
        const XSKMAP: u32 = 17;
        const PROG_XDP: u32 = 6;
        const ATTACH_XDP: u32 = 37;
        let mode: u32 = match attach {
            Attach::Generic => 2,
            Attach::Native => 4,
        };
        // map_type, key_size; value_size, max_entries.
        let map = bpf_fd(MAP_CREATE, &mut { [pair(XSKMAP, 4), pair(4, 64), 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] })?;
        let program = [
            insn(0x61, 0x12, 16, 0),              // r2 = ctx->rx_queue_index
            insn(0x18, 0x11, 0, map.as_raw_fd()), // r1 = the map (two slots)
            0,
            insn(0xb7, 0x03, 0, 2), // r3 = XDP_PASS, for a queue with no socket
            insn(0x85, 0, 0, 51),   // call bpf_redirect_map
            insn(0x95, 0, 0, 0),    // exit
        ];
        let license = c"GPL";
        // prog_type, insn_cnt; insns; license; then zeroes up to expected_attach_type, the high
        // half of the union's eighth word.
        let mut load = [0; 15];
        load[..3].copy_from_slice(&[pair(PROG_XDP, 6), program.as_ptr().addr() as u64, license.as_ptr().addr() as u64]);
        load[8] = pair(0, ATTACH_XDP);
        let program_fd = bpf_fd(PROG_LOAD, &mut load)?;
        // prog_fd, target_ifindex; attach_type, flags.
        let link = bpf_fd(LINK_CREATE, &mut {
            [pair(program_fd.as_raw_fd().cast_unsigned(), ifindex), pair(ATTACH_XDP, mode), 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        })?;
        Ok(Self { map, _link: link })
    }

    /// Puts `socket` in the map at `queue`: the frames that arrive on that queue go to it from
    /// now on. The entry is gone when the socket closes.
    pub(crate) fn steer(&self, queue: u32, socket: &impl AsFd) -> io::Result<()> {
        const MAP_UPDATE_ELEM: c_int = 2;
        let (key, value) = (queue, map_value(socket));
        // map_fd; key; value; flags.
        let mut update = [0; 15];
        update[..3].copy_from_slice(&[pair(self.map.as_raw_fd().cast_unsigned(), 0), (&raw const key).addr() as u64, (&raw const value).addr() as u64]);
        bpf(MAP_UPDATE_ELEM, &mut update).map(drop)
    }
}

/// Steers the frames of `queue` of the interface `ifindex` to `socket`, with a program attached
/// in generic mode.
pub(crate) fn steer(ifindex: u32, queue: u32, socket: &impl AsFd) -> io::Result<Steering> {
    let steering = Steering::attach(ifindex, Attach::Generic)?;
    steering.steer(queue, socket)?;
    Ok(steering)
}

/// The value of an `XSKMAP` entry: the socket's descriptor.
fn map_value(socket: &impl AsFd) -> u32 {
    socket.as_fd().as_raw_fd().cast_unsigned()
}
