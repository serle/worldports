//! Conformance of the completion ring's operations: pushes and chains checked whole, the submit,
//! the bounded wait, completions lent one at a time, a full submission queue and a full
//! completion queue, cancels and timeouts, the NVMe refusals, and the drop's drain.

use std::{
    io::{self, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    time::{Duration, Instant},
};

use worldports::{AsDescriptor, Cns, Completion, EventfdFlags, Interest, MemfdFlags, NvmeCmd, NvmeNamespace, RingConfig, RingOp, RwFlags, SyncKind, Token, World, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted, os_ring::small};

/// A completion as the cases compare it: its token and its result, its bytes when it has some.
fn shown(c: &impl Completion) -> String {
    let result = match c.result() {
        Ok(n) => format!("{n}"),
        Err(e) => e.raw_os_error().map_or_else(|| format!("{:?}", e.kind()), |n| format!("errno {n}")),
    };
    let bytes = c.bytes();
    if bytes.is_empty() {
        format!("{}:{result}", c.token().0)
    } else {
        format!("{}:{result} {:?}", c.token().0, String::from_utf8_lossy(bytes))
    }
}

/// Reads every completion posted, in order, as [`shown`] does.
fn drained<W: World>(w: &W, ring: &mut worldports::RingOf<W>) -> Vec<String> {
    let os = w.os();
    let mut out = Vec::new();
    while let Some(c) = os.ring_next(ring).expect("ring_next") {
        out.push(shown(&c));
    }
    out
}

/// An answer's error: its errno, or its kind.
fn why(e: &io::Error) -> String {
    e.raw_os_error().map_or_else(|| format!("{:?}", e.kind()), |n| format!("errno {n}"))
}

/// A ring's operations through one life: a chained write and fsync, a read back, a poll
/// cancelled by token, a cancel of nothing, a timeout, a full submission queue, a completion
/// queue overfilled and drained, refusals that hand every claim back, and the NVMe refusals.
pub(crate) fn ops<W: World>(w: &W) -> Vec<String>
where
    for<'a> BorrowedFd<'a>: AsDescriptor<W::Os>,
{
    let os = w.os();
    let soon = |ms| w.clock().now() + Duration::from_millis(ms);
    let mut out = Vec::new();
    let mut ring = os.ring_setup(RingConfig { files: 4, ..small() }).expect("ring_setup");
    let memfd = os.memfd_create(c"ring-ops", MemfdFlags::CLOEXEC).expect("memfd_create");
    let file = os.ring_register(&mut ring, &memfd).expect("ring_register");

    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPX 4500P").expect("ring_fill");
    let chain = [RingOp::write(&file, Some(0), s, RwFlags::empty(), Token(1)), RingOp::fsync(&file, SyncKind::Data, Token(2))];
    os.ring_push_chain(&mut ring, chain).map_err(|e| e.error).expect("ring_push_chain");
    out.push(format!("entered {:?}", os.ring_enter_by(&mut ring, 2, soon(1000))));
    out.push(format!("chain {:?}", drained(w, &mut ring)));

    let s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_push(&mut ring, RingOp::read(&file, Some(0), s, RwFlags::empty(), Token(3)))
        .map_err(|e| e.error)
        .expect("ring_push");
    out.push(format!("submitted {:?}", os.ring_submit(&mut ring)));
    out.push(format!("waited {:?}", os.ring_enter_by(&mut ring, 1, soon(1000))));
    {
        let mut c = os.ring_next(&mut ring).expect("ring_next").expect("the read");
        out.push(format!("read {}", shown(&c)));
        let kept = c.take_slot().expect("the read's slot");
        out.push(format!("taken twice {:?}", c.take_slot().is_none()));
        drop(c);
        // A slot read into keeps the read's length: written back, it writes those bytes.
        os.ring_push(&mut ring, RingOp::write(&file, Some(9), kept, RwFlags::empty(), Token(23)))
            .map_err(|e| e.error)
            .expect("ring_push");
        os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
        out.push(format!("written back {:?}", drained(w, &mut ring)));
    }

    let quiet = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let polled = os.ring_register(&mut ring, &quiet).expect("ring_register");
    os.ring_push(&mut ring, RingOp::poll_add(&polled, Interest::READABLE, Token(4)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    os.ring_push(&mut ring, RingOp::cancel(Token(4), Token(5))).map_err(|e| e.error).expect("ring_push");
    os.ring_push(&mut ring, RingOp::cancel(Token(99), Token(6))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 3, soon(1000)).expect("ring_enter_by");
    let mut cancels = drained(w, &mut ring);
    cancels.sort();
    out.push(format!("cancels {cancels:?}"));

    let broken = [RingOp::cancel(Token(98), Token(18)), RingOp::nop(Token(19))];
    os.ring_push_chain(&mut ring, broken).map_err(|e| e.error).expect("ring_push_chain");
    os.ring_enter_by(&mut ring, 2, soon(1000)).expect("ring_enter_by");
    out.push(format!("a failed link cancels the rest {:?}", drained(w, &mut ring)));

    let start = Instant::now();
    os.ring_push(&mut ring, RingOp::timeout(soon(20), Token(7))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
    out.push(format!("timeout {:?} after 20 ms {}", drained(w, &mut ring), start.elapsed() >= Duration::from_millis(15)));

    let start = Instant::now();
    out.push(format!("nothing to wait for {:?}", os.ring_enter_by(&mut ring, 1, soon(20))));
    out.push(format!("at the deadline {}", start.elapsed() >= Duration::from_millis(15)));
    out.push(format!("empty {:?}", os.ring_next(&mut ring).expect("ring_next").is_none()));

    let mut pushed = 0;
    let refused = loop {
        match os.ring_push(&mut ring, RingOp::nop(Token(100 + pushed))) {
            Ok(()) => pushed += 1,
            Err(e) => break e,
        }
    };
    out.push(format!("full queue after {pushed}: {:?}, handed back {}", refused.error.kind(), refused.value.token().0));
    os.ring_push_or_submit(&mut ring, refused.value).map_err(|e| e.error).expect("ring_push_or_submit");
    let refused = loop {
        match os.ring_push_or_submit(&mut ring, RingOp::nop(Token(100 + pushed))) {
            Ok(()) => pushed += 1,
            Err(e) => break e,
        }
    };
    out.push(format!("books full after {pushed}: {:?}", refused.error.kind()));
    drop(refused);
    os.ring_enter_by(&mut ring, 16, soon(1000)).expect("ring_enter_by");
    out.push(format!("drained {}", drained(w, &mut ring).len()));

    let busy = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let busy_file = os.ring_register(&mut ring, &busy).expect("ring_register");
    os.ring_push(&mut ring, RingOp::poll_multishot(&busy_file, Interest::READABLE, Token(17)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    for _ in 0..40 {
        os.eventfd_write(&busy, 1).expect("eventfd_write");
        let _ = os.eventfd_read(&busy).expect("eventfd_read");
    }
    os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
    let shots = drained(w, &mut ring);
    out.push(format!("past the completion queue {} {:?}", shots.len() > 16, shots.first()));
    os.ring_unregister(&mut ring, busy_file).expect("ring_unregister");
    os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
    // The kernel ends a multishot whose completion found the queue full: nothing is left to cancel.
    out.push(format!("multishot ended {:?}", drained(w, &mut ring).last()));

    let mut big = os.ring_setup(RingConfig { big_entries: true, ..small() }).expect("a ring of big entries");
    let on_big = os.ring_register(&mut big, &memfd).expect("ring_register");
    let s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    let foreign = os
        .ring_push(&mut ring, RingOp::write(&on_big, None, s, RwFlags::empty(), Token(8)))
        .expect_err("another ring's fixed file");
    out.push(format!("foreign file {:?}", foreign.error.kind()));
    let s = foreign.value.into_slot().expect("the slot, handed back");
    let long = [const { None::<()> }; 9].map(|_| RingOp::nop(Token(9)));
    out.push(format!("chain past the queue {:?}", os.ring_push_chain(&mut ring, long).map_err(|e| e.error.kind())));
    let group = os.ring_recv_group(&ring).expect("ring_recv_group");
    let multi = [RingOp::recv_multishot(&polled, group, Token(10)), RingOp::write(&file, None, s, RwFlags::empty(), Token(11))];
    let refused = os.ring_push_chain(&mut ring, multi).expect_err("a multishot in a chain");
    out.push(format!("multishot chain {:?}", refused.error.kind()));
    let [_, write] = refused.value;
    os.ring_give_back(&mut ring, write.into_slot().expect("the write's slot")).expect("ring_give_back");
    // SAFETY: an NVMe Flush (opcode 0), which moves no data and no metadata; refused at the push.
    let flush = unsafe { RingOp::nvme_raw(&file, NvmeCmd::default(), None, Token(12)) };
    out.push(format!("nvme on small entries {:?}", os.ring_push(&mut ring, flush).map_err(|e| e.error.kind())));
    out.push(format!("namespace of a memfd {:?}", os.nvme_namespace(&memfd).map_err(|e| e.kind())));
    out.push(format!("identify of a memfd {:?}", os.nvme_identify(&memfd, Cns::Controller).map_err(|e| e.kind())));

    // SAFETY: as above.
    let flush = unsafe { RingOp::nvme_raw(&on_big, NvmeCmd::default(), None, Token(13)) };
    out.push(format!("nvme on no namespace {:?}", os.ring_push(&mut big, flush).map_err(|e| e.error.kind())));
    os.ring_push(&mut big, RingOp::nop(Token(14))).map_err(|e| e.error).expect("a big ring runs a nop");
    os.ring_enter_by(&mut big, 1, soon(1000)).expect("ring_enter_by");
    out.push(format!("big {:?}", drained(w, &mut big)));
    os.ring_unregister(&mut big, on_big).expect("ring_unregister");

    let null = std::fs::File::open("/dev/null").expect("/dev/null");
    let null_fd = null.as_fd();
    out.push(format!("namespace of /dev/null {}", os.nvme_namespace(&null_fd).map_or_else(|e| why(&e), |_| "a namespace".to_owned())));
    for cns in [Cns::Controller, Cns::Namespace] {
        out.push(format!(
            "identify {cns:?} of /dev/null {}",
            os.nvme_identify(&null_fd, cns).map_or_else(|e| why(&e), |_| "a page".to_owned())
        ));
    }
    let null_file = os.ring_register(&mut big, &null_fd).expect("a character device registers");
    os.ring_unregister(&mut big, null_file).expect("ring_unregister");

    let (mine, theirs) = UnixStream::pair().expect("socketpair");
    let sock = os.ring_register(&mut ring, &mine.as_fd()).expect("ring_register");
    os.ring_push(&mut ring, RingOp::recv(&sock, group, Token(15))).map_err(|e| e.error).expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    (&theirs).write_all(b"SPXW 6100C").expect("write");
    os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
    out.push(format!("recv {:?}", drained(w, &mut ring)));
    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPX 4400P").expect("ring_fill");
    os.ring_push(&mut ring, RingOp::send(&sock, s, Token(20))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
    out.push(format!("send {:?}", drained(w, &mut ring)));
    let mut got = [0; 16];
    let n = (&theirs).read(&mut got).expect("read");
    out.push(format!("the peer read {:?}", String::from_utf8_lossy(&got[..n])));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let at = listener.local_addr().expect("local_addr");
    let listening = os.ring_register(&mut ring, &listener.as_fd()).expect("ring_register");
    for token in [21, 22] {
        os.ring_push(&mut ring, RingOp::accept(&listening, Token(token))).map_err(|e| e.error).expect("ring_push");
        os.ring_submit(&mut ring).expect("ring_submit");
        let mut peer = TcpStream::connect(at).expect("connect");
        os.ring_enter_by(&mut ring, 1, soon(1000)).expect("ring_enter_by");
        let mut c = os.ring_next(&mut ring).expect("ring_next").expect("the accept");
        if token == 21 {
            let accepted = c.take_fixed_file().expect("the accepted socket");
            out.push(format!("accepted {} taken twice {}", c.token().0, c.take_fixed_file().is_none()));
            drop(c);
            os.ring_unregister(&mut ring, accepted).expect("ring_unregister");
        } else {
            // Not taken: its drop unregisters the accepted socket, which closes it.
            out.push(format!("accepted {} left", c.token().0));
            drop(c);
            peer.set_read_timeout(Some(Duration::from_secs(1))).expect("set_read_timeout");
            out.push(format!("the peer reads {:?}", peer.read(&mut [0; 1]).map_err(|e| e.kind())));
        }
    }
    os.ring_unregister(&mut ring, listening).expect("ring_unregister");

    os.ring_push(&mut ring, RingOp::poll_add(&polled, Interest::READABLE, Token(16)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    let mut nops = 0;
    while os.ring_push(&mut ring, RingOp::nop(Token(30))).is_ok() {
        nops += 1;
    }
    // The queue is full, so the unregister's cancel is owed: the first submit makes room, the
    // second pushes the cancel and hands it to the kernel.
    os.ring_unregister(&mut ring, polled).expect("an entry a poll names closes");
    out.push(format!("closing {} behind {nops} nops", os.ring_stats(&ring).expect("ring_stats").closing));
    os.ring_submit(&mut ring).expect("ring_submit");
    os.ring_submit(&mut ring).expect("ring_submit");
    let closed: Vec<_> = drained(w, &mut ring).into_iter().filter(|c| !c.starts_with("30:")).collect();
    out.push(format!("closed {closed:?}"));
    for f in [file, sock] {
        os.ring_unregister(&mut ring, f).expect("ring_unregister");
    }
    os.ring_enter_by(&mut ring, 0, soon(1000)).expect("ring_enter_by");
    drained(w, &mut ring);
    let st = os.ring_stats(&ring).expect("ring_stats");
    out.push(format!("end in flight {} lent {} closing {}", st.in_flight, st.lent, st.closing));
    out
}

/// Doors: `os.ring_push`, `os.ring_push_chain`, `os.ring_push_or_submit`, `os.ring_submit`,
/// `os.ring_enter_by`, `os.ring_next`, `os.nvme_namespace`, `os.nvme_identify`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn ring_operations_answer_alike() {
    let host = ops(&Host);
    assert_eq!(
        host,
        [
            "entered Ok(Some(2))",
            "chain [\"1:9\", \"2:0\"]",
            "submitted Ok(1)",
            "waited Ok(Some(0))",
            "read 3:9 \"SPX 4500P\"",
            "taken twice true",
            "written back [\"23:9\"]",
            "cancels [\"4:errno 125\", \"5:0\", \"6:errno 2\"]",
            "a failed link cancels the rest [\"18:errno 2\", \"19:errno 125\"]",
            "timeout [\"7:TimedOut\"] after 20 ms true",
            "nothing to wait for Ok(None)",
            "at the deadline true",
            "empty true",
            "full queue after 8: ResourceBusy, handed back 108",
            "books full after 15: ResourceBusy",
            "drained 16",
            "past the completion queue true Some(\"17:1\")",
            "multishot ended None",
            "foreign file InvalidInput",
            "chain past the queue Err(InvalidInput)",
            "multishot chain InvalidInput",
            "nvme on small entries Err(InvalidInput)",
            "namespace of a memfd Err(InvalidInput)",
            "identify of a memfd Err(InvalidInput)",
            "nvme on no namespace Err(InvalidInput)",
            "big [\"14:0\"]",
            "namespace of /dev/null errno 25",
            "identify Controller of /dev/null errno 25",
            "identify Namespace of /dev/null errno 25",
            "recv [\"15:10 \\\"SPXW 6100C\\\"\"]",
            "send [\"20:9\"]",
            "the peer read \"SPX 4400P\"",
            "accepted 21 taken twice true",
            "accepted 22 left",
            "the peer reads Ok(0)",
            "closing 1 behind 8 nops",
            "closed [\"16:errno 125\"]",
            "end in flight 0 lent 0 closing 0",
        ]
    );
    alike(&host, &ops(&parts! {}));
    alike(&host, &ops(&counted()));
}

/// The NVMe pushes' own checks, on `/dev/null` standing for a namespace device: a namespace of
/// another device, a format with metadata, a transfer of no blocks, of part of one or of more than
/// 65,536; a well-formed command reaches the device, whose passthrough answers success and moves
/// nothing.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn nvme_pushes_check_the_namespace_and_the_transfer() {
    let os = Host.os();
    let null = std::fs::File::open("/dev/null").expect("/dev/null");
    let rdev = std::os::unix::fs::MetadataExt::rdev(&null.metadata().expect("metadata"));
    let mut ring = os
        .ring_setup(RingConfig {
            big_entries: true,
            slot_len: 1 << 17,
            send_slots: 1,
            ..small()
        })
        .expect("ring_setup");
    let file = os.ring_register(&mut ring, &null.as_fd()).expect("ring_register");
    let namespace = |rdev, lba_size, metadata_size| {
        // SAFETY: not the values of any NVMe device: each push below is refused before the
        // command is written, or reaches `/dev/null`, whose passthrough (`uring_cmd_null`)
        // answers without touching memory.
        unsafe { NvmeNamespace::from_parts(rdev, 1, lba_size, metadata_size, false) }
    };
    let mut out = Vec::new();
    let push = |ring: &mut _, ns: &NvmeNamespace, len: usize| {
        let mut s = os.ring_take_slot(ring).expect("ring_take_slot").expect("a slot");
        os.ring_set_len(ring, &mut s, len).expect("ring_set_len");
        match os.ring_push(ring, RingOp::nvme_read(&file, ns, 0, s, Token(1))) {
            Ok(()) => "pushed".to_owned(),
            Err(e) => {
                os.ring_give_back(ring, e.value.into_slot().expect("the slot, handed back")).expect("ring_give_back");
                format!("{:?}", e.error.kind())
            }
        }
    };
    out.push(push(&mut ring, &namespace(rdev + 1, 512, 0), 4096));
    out.push(push(&mut ring, &namespace(rdev, 512, 8), 4096));
    out.push(push(&mut ring, &namespace(rdev, 512, 0), 0));
    out.push(push(&mut ring, &namespace(rdev, 512, 0), 4000));
    out.push(push(&mut ring, &namespace(rdev, 1, 0), (1 << 16) + 1));
    out.push(push(&mut ring, &namespace(rdev, 512, 0), 4096));
    os.ring_enter_by(&mut ring, 1, Host.clock().now() + Duration::from_secs(1)).expect("ring_enter_by");
    let c = os.ring_next(&mut ring).expect("ring_next").expect("the command's completion");
    out.push(format!("{:?} {:?} {}", c.result().ok(), c.nvme().map(|n| n.status), c.bytes().len()));
    drop(c);
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
    assert_eq!(out, ["InvalidInput", "Unsupported", "InvalidInput", "InvalidInput", "InvalidInput", "pushed", "Some(0) Some(0) 4096"]);
    assert_eq!(os.ring_stats(&ring).expect("ring_stats").lent, 0, "every refused slot was handed back");
}

/// The operations every world's ring runs, the bench's simulated one included: a chained write
/// and fsync, a read back, a nop, a cancel of nothing, a full queue, a refusal that hands the
/// slot back, and the books at the end.
fn basics<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let soon = w.clock().now() + Duration::from_secs(1);
    let mut out = Vec::new();
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let memfd = os.memfd_create(c"ring-basics", MemfdFlags::CLOEXEC).expect("memfd_create");
    let file = os.ring_register(&mut ring, &memfd).expect("ring_register");
    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPX 4500P").expect("ring_fill");
    let chain = [RingOp::write(&file, Some(0), s, RwFlags::empty(), Token(1)), RingOp::fsync(&file, SyncKind::All, Token(2))];
    os.ring_push_chain(&mut ring, chain).map_err(|e| e.error).expect("ring_push_chain");
    os.ring_enter_by(&mut ring, 2, soon).expect("ring_enter_by");
    out.push(format!("chain {:?}", drained(w, &mut ring)));
    let s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_push(&mut ring, RingOp::read(&file, Some(4), s, RwFlags::empty(), Token(3)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_push(&mut ring, RingOp::nop(Token(4))).map_err(|e| e.error).expect("ring_push");
    os.ring_push(&mut ring, RingOp::cancel(Token(99), Token(5))).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 3, soon).expect("ring_enter_by");
    // Completions are posted in the order the operations end, which no world promises here.
    let mut ended = drained(w, &mut ring);
    ended.sort();
    out.push(format!("read, nop, cancel {ended:?}"));
    let mut pushed = 0;
    while os.ring_push(&mut ring, RingOp::nop(Token(6))).is_ok() {
        pushed += 1;
    }
    out.push(format!("full after {pushed}"));
    os.ring_enter_by(&mut ring, pushed, soon).expect("ring_enter_by");
    out.push(format!("drained {}", drained(w, &mut ring).len()));
    // A send on a file that is not a socket completes with `ENOTSOCK`, its slot back home.
    let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
    os.ring_fill(&mut ring, &mut s, b"SPX").expect("ring_fill");
    os.ring_push(&mut ring, RingOp::send_to(&file, s, "127.0.0.1:9".parse().expect("an address"), Token(7)))
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_enter_by(&mut ring, 1, soon).expect("ring_enter_by");
    out.push(format!("send_to a memory file {:?}", drained(w, &mut ring)));
    let foreign = os.ring_setup(small()).expect("ring_setup");
    let refused = os
        .ring_push(&mut ring, RingOp::recv_msg(&file, os.ring_recv_group(&foreign).expect("ring_recv_group"), Token(8)))
        .expect_err("refused");
    out.push(format!("recv_msg from another ring's pool {:?}", refused.error.kind()));
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
    let st = os.ring_stats(&ring).expect("ring_stats");
    out.push(format!("end in flight {} lent {}", st.in_flight, st.lent));
    out
}

/// The bench's ring, built outside worldports from the contract's implementor surface, answers
/// as `Host`'s does.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_benchs_ring_answers_as_the_hosts() {
    let host = basics(&Host);
    assert_eq!(
        host,
        [
            "chain [\"1:9\", \"2:0\"]",
            "read, nop, cancel [\"3:5 \\\"4500P\\\"\", \"4:0\", \"5:errno 2\"]",
            "full after 8",
            "drained 8",
            "send_to a memory file [\"7:errno 88\"]",
            "recv_msg from another ring's pool InvalidInput",
            "end in flight 0 lent 0",
        ]
    );
    alike(&host, &basics(&outside::Bench::new()));
}

/// On the machine's NVMe namespaces (`/dev/ngXnY`, read only): the namespace and an Identify
/// page read through the device, a block read through a ring of big entries, a flush through
/// `nvme_raw`, and a namespace of another device refused. Skipped, saying so, when no namespace
/// device can be opened.
#[cfg(feature = "test_hw")]
#[test]
#[cfg_attr(miri, ignore = "devices")]
fn nvme_reads_a_block_through_the_ring() {
    let devices: Vec<_> = (0..4).filter_map(|n| std::fs::File::open(format!("/dev/ng{n}n1")).ok()).collect();
    let Some(first) = devices.first() else {
        let _ = writeln!(io::stderr(), "skipped: no NVMe namespace device can be opened");
        return;
    };
    let os = Host.os();
    let fd = first.as_fd();
    let ns = os.nvme_namespace(&fd).expect("nvme_namespace");
    let page = os.nvme_identify(&fd, Cns::Controller).expect("nvme_identify");
    assert_ne!(&page.as_bytes()[..2], [0, 0], "a controller has a vendor id");
    let lba = ns.lba_size();
    let mut ring = os
        .ring_setup(RingConfig {
            big_entries: true,
            slot_len: lba.max(4096),
            ..small()
        })
        .expect("ring_setup");
    let file = os.ring_register(&mut ring, &fd).expect("ring_register");
    let soon = || Host.clock().now() + Duration::from_secs(5);
    if ns.metadata_size() == 0 {
        let mut s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
        os.ring_set_len(&mut ring, &mut s, lba as usize).expect("ring_set_len");
        os.ring_push(&mut ring, RingOp::nvme_read(&file, &ns, 0, s, Token(1))).map_err(|e| e.error).expect("ring_push");
        os.ring_enter_by(&mut ring, 1, soon()).expect("ring_enter_by");
        let c = os.ring_next(&mut ring).expect("ring_next").expect("the read");
        assert_eq!((c.nvme().map(|n| n.status), c.bytes().len()), (Some(0), lba as usize));
    }
    // SAFETY: an NVMe Flush (opcode 0) moves no data and no metadata.
    let flush = unsafe { RingOp::nvme_raw(&file, NvmeCmd::default(), None, Token(2)) };
    os.ring_push(&mut ring, flush).map_err(|e| e.error).expect("ring_push");
    os.ring_enter_by(&mut ring, 1, soon()).expect("ring_enter_by");
    let c = os.ring_next(&mut ring).expect("ring_next").expect("the flush");
    assert_eq!(c.nvme().map(|n| n.status), Some(0));
    drop(c);
    if let Some(second) = devices.get(1) {
        let other = os.nvme_namespace(&second.as_fd()).expect("nvme_namespace");
        let s = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
        let refused = os.ring_push(&mut ring, RingOp::nvme_read(&file, &other, 0, s, Token(3))).expect_err("another device's namespace");
        assert_eq!(refused.error.kind(), io::ErrorKind::InvalidInput);
        os.ring_give_back(&mut ring, refused.value.into_slot().expect("the slot")).expect("ring_give_back");
    }
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
}
