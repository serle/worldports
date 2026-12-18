//! Every call of the completion ring, and the NVMe reads, each made once at a site.

use std::{ptr::NonNull, time::Duration};

use worldports::{
    Cns, DmaBuf, EventfdFlags, Interest, MapFlags, Mapping, MemfdFlags, Prot, RingConfig, RingIdentity, RingOf, RingOp, Token, World, ZcrxConfig, conformance::Breach, os_calls, prelude::*,
};

use super::{Lines, told};
use crate::os_ring::small;

/// A ring with a far timeout in flight, and a file given back under a poll, which the ring
/// empties once it sees the poll cancelled.
fn waiting<W: World>(w: &W) -> RingOf<W> {
    let os = w.os();
    let idle = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let file = os.ring_register(&mut ring, &idle).expect("ring_register");
    os.ring_push(&mut ring, RingOp::poll_add(&file, Interest::READABLE, Token(1))).expect("ring_push");
    let far = w.clock().now() + Duration::from_secs(60);
    os.ring_push(&mut ring, RingOp::timeout(far, Token(2))).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
    ring
}

/// A ring's calls; its answer is the lines they were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn ring<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let passed = w.clock().now();
    let fd = told!(lines, w, os_calls::Eventfd, eventfd(0, EventfdFlags::empty())).expect("eventfd");
    let mut r = told!(lines, w, os_calls::RingSetup, ring_setup(small())).expect("ring_setup");
    let file = told!(lines, w, os_calls::RingRegister, ring_register(&mut r, &fd)).expect("ring_register");
    let _ = told!(lines, w, os_calls::RingRecvGroup, ring_recv_group(&r));
    let _ = told!(lines, w, os_calls::RingNewRecvGroup, ring_new_recv_group(&mut r, 2));
    let mut slot = told!(lines, w, os_calls::RingTakeSlot, ring_take_slot(&mut r)).expect("ring_take_slot").expect("a slot");
    let _ = told!(lines, w, os_calls::RingFill, ring_fill(&mut r, &mut slot, b"SPX"));
    let _ = told!(lines, w, os_calls::RingFillAt, ring_fill_at(&mut r, &mut slot, 3, b"W"));
    let _ = told!(lines, w, os_calls::RingSetLen, ring_set_len(&mut r, &mut slot, 4));
    let _ = told!(lines, w, os_calls::RingSlotBytesMut, ring_slot_bytes_mut(&mut r, &slot));
    let _ = told!(lines, w, os_calls::RingGiveBack, ring_give_back(&mut r, slot));
    let _ = told!(lines, w, os_calls::RingPush, ring_push(&mut r, RingOp::nop(Token(1))));
    let _ = told!(lines, w, os_calls::RingPushChain, ring_push_chain(&mut r, [RingOp::nop(Token(2)), RingOp::nop(Token(3))]));
    while w.os().ring_push(&mut r, RingOp::nop(Token(4))).is_ok() {}
    // The queue is full, so this one submits it and pushes again.
    let _ = told!(lines, w, os_calls::RingPushOrSubmit, ring_push_or_submit(&mut r, RingOp::nop(Token(5))));
    let _ = told!(lines, w, os_calls::RingSubmit, ring_submit(&mut r));
    let _ = told!(lines, w, os_calls::RingEnterBy, ring_enter_by(&mut r, 3, passed));
    drop(told!(lines, w, os_calls::RingNext, ring_next(&mut r)));
    let _ = told!(lines, w, os_calls::RingStats, ring_stats(&r));
    let mut single = told!(lines, w, os_calls::RingSetupSingleIssuer, ring_setup_single_issuer(small())).expect("ring_setup_single_issuer");
    drop(told!(lines, w, os_calls::RingSetupPolled, ring_setup_polled(small())));
    let area = w.os().mmap_anon(1 << 16, Prot::READ | Prot::WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let at = NonNull::new(area.as_ptr()).expect("a mapping is never at 0");
    let cfg = ZcrxConfig { ifindex: 1, ..ZcrxConfig::default() };
    // SAFETY: the program's own mapping, dropped after the ring and never read: refused without
    // `CAP_NET_ADMIN`, and the loopback cannot take it with it.
    let _ = unsafe { told!(lines, w, os_calls::RingZcrxRegister, ring_zcrx_register(&mut single, &cfg, at, area.len())) };
    if let Ok(fd) = w.os().memfd_create(c"told-zcrx", MemfdFlags::CLOEXEC) {
        let buf = DmaBuf::from_exported(fd, 4096);
        // SAFETY: a memfd the program never maps, so no reference points into it.
        let _ = unsafe { told!(lines, w, os_calls::RingZcrxRegisterDmaBuf, ring_zcrx_register_dma_buf(&mut single, &cfg, &buf)) };
    }
    let busy = waiting(w);
    let _ = told!(lines, w, os_calls::RingClose, ring_close(busy));
    let busy = waiting(w);
    let _ = told!(lines, w, os_calls::RingCloseBy, ring_close_by(busy, passed));
    let other = RingIdentity::new();
    let piece = other.zcrx_buf(0, 0, 64);
    let _ = told!(lines, w, os_calls::RingZcrxBytes, ring_zcrx_bytes(&single, &piece)).map(<[u8]>::len);
    let _ = told!(lines, w, os_calls::RingZcrxRefill, ring_zcrx_refill(&mut single, piece));
    drop(single);
    let mut fixed = w.os().ring_setup(RingConfig { buffers: 1, ..small() }).expect("ring_setup");
    let m = w.os().mmap_anon(4096, Prot::READ | Prot::WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let at = NonNull::new(m.as_ptr()).expect("a mapping is never at 0");
    // SAFETY: the program's own mapping, which no operation names; it is unmapped after the claim
    // is given back.
    let buffer = unsafe { told!(lines, w, os_calls::RingRegisterBuffer, ring_register_buffer(&mut fixed, at, m.len())) }.expect("ring_register_buffer");
    if let Ok(release) = told!(lines, w, os_calls::RingUnregisterBuffer, ring_unregister_buffer(&mut fixed, buffer)) {
        let _ = told!(lines, w, os_calls::RingBufferReleased, ring_buffer_released(&fixed, release));
    }
    let mut releases = Vec::new();
    let _ = told!(lines, w, os_calls::RingReleasedBuffers, ring_released_buffers(&mut fixed, &mut releases));
    let _ = told!(lines, w, os_calls::RingUnregister, ring_unregister(&mut r, file));
    // Refused: an eventfd is no NVMe device.
    let _ = told!(lines, w, os_calls::NvmeIdentify, nvme_identify(&fd, Cns::Controller));
    let _ = told!(lines, w, os_calls::NvmeNamespace, nvme_namespace(&fd));
    Ok(lines.text())
}
