//! `io_uring` zero-copy receive where no card offers it: the registration refused, and the calls
//! on a queue's buffers refusing those of another ring.

use core::ptr::NonNull;
use std::{
    format,
    io::{self, ErrorKind},
};

use super::{
    Breach,
    case::Case,
    ring::{refusal, small},
};
use crate::{Clock, MapFlags, Mapping, Net, Os, Prot, RingIdentity, RingOp, Token, World, ZcrxConfig};

const REGISTER: &str = "os.ring_zcrx_register";
const PUSH: &str = "os.ring_push";
const BYTES: &str = "os.ring_zcrx_bytes";
const REFILL: &str = "os.ring_zcrx_refill";

/// `EOPNOTSUPP`, the kernel's answer for a driver that cannot restart a queue over other memory.
const EOPNOTSUPP: i32 = 95;

/// Checks the zero-copy receive's refusals on a single-issuer ring.
///
/// Registering the loopback's receive queue is `PermissionDenied` for a program without
/// `CAP_NET_ADMIN`, and with it the kernel's `EOPNOTSUPP`, as the loopback cannot restart a
/// queue over other memory. A refill ring of no entries and an area off a page are
/// `InvalidInput`, asked of no kernel. A receive naming another ring's queue is refused at the
/// push with `InvalidInput`, and so are the bytes and the refill of another ring's buffer, the
/// refill handing it back.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "registrations of an area the case never reads, each refused before the card is armed")]
pub fn zcrx_refusals<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os, net) = (Case::new("zcrx_refusals", w.clock()), w.os(), w.net());
    let area = case.setup("os.mmap_anon", os.mmap_anon(1 << 16, Prot::READ | Prot::WRITE, MapFlags::PRIVATE))?;
    let at = NonNull::new(area.as_ptr()).ok_or_else(|| case.breach("os.mmap_anon", "answered a mapping at 0"))?;
    let lo = case.setup("net.if_nametoindex", net.if_nametoindex("lo"))?;
    let mut ring = case.setup("os.ring_setup_single_issuer", os.ring_setup_single_issuer(small()))?;
    let cfg = ZcrxConfig { ifindex: lo, ..ZcrxConfig::default() };
    // SAFETY: the area is the case's own mapping, dropped after the ring, and never read: whatever
    // the card wrote, no reference points into it.
    let registered = unsafe { os.ring_zcrx_register(&mut ring, &cfg, at, area.len()) };
    match registered {
        Err(e) if e.kind() == ErrorKind::PermissionDenied || e.raw_os_error() == Some(EOPNOTSUPP) => {}
        other => {
            let other = case.served(REGISTER, other)?;
            return Err(case.breach(REGISTER, format!("answered {other:?} for the loopback, not `PermissionDenied` or `EOPNOTSUPP`")));
        }
    }
    let none = ZcrxConfig { refill_entries: 0, ..cfg };
    // SAFETY: as above.
    let empty = unsafe { os.ring_zcrx_register(&mut ring, &none, at, area.len()) };
    invalid(&case, REGISTER, empty.map(drop), "a refill ring of no entries")?;
    let off_page = NonNull::new(area.as_ptr().wrapping_add(1)).unwrap_or(at);
    // SAFETY: as above.
    invalid(&case, REGISTER, unsafe { os.ring_zcrx_register(&mut ring, &cfg, off_page, 4096) }.map(drop), "an area off a page")?;
    let other = RingIdentity::new();
    let (file, queue) = (other.fixed_file(0, 0, None), other.zcrx_queue(0));
    let pushed = os.ring_push(&mut ring, RingOp::recv_zc(&file, &queue, Token(1))).map_err(refusal);
    let _ = other.retire_fixed_file(file);
    invalid(&case, PUSH, pushed, "a receive naming another ring's queue")?;
    let buf = other.zcrx_buf(0, 0, 64);
    invalid(&case, BYTES, os.ring_zcrx_bytes(&ring, &buf).map(drop), "another ring's buffer")?;
    match os.ring_zcrx_refill(&mut ring, buf) {
        Err(refused) if refused.error.kind() == ErrorKind::InvalidInput && refused.value.ring() == other.id() => Ok(()),
        Err(refused) => {
            let error = case.served(REFILL, Err::<(), _>(refused.error))?;
            Err(case.breach(REFILL, format!("answered {error:?} for another ring's buffer, not `InvalidInput`")))
        }
        Ok(()) => Err(case.breach(REFILL, "took another ring's buffer")),
    }
}

/// Ensures `answer` is `InvalidInput`, for `what`.
fn invalid<C: Clock>(case: &Case<C>, call: &'static str, answer: io::Result<()>, what: &str) -> Result<(), Breach> {
    let answer = case.served(call, answer)?;
    case.ensure(matches!(&answer, Err(e) if e.kind() == ErrorKind::InvalidInput), call, || {
        format!("answered {answer:?} for {what}, not `InvalidInput`")
    })
}
