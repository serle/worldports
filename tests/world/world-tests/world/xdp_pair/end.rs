//! One end of a cabled pair: a UMEM, a socket on one queue of the port, and the cases' frames.

use std::{
    fs, io,
    time::{Duration, Instant},
};

use worldports::{CpuSet, Frame, Frames, Outgoing, PageSize, Received, SockOpt, XdpBind, XdpChunkSize, XdpMode, XdpUmemConfig, prelude::*};
use worldports_host::{Host, LibcXdpRx, LibcXdpTx, LibcXdpUmem};

use crate::xdp::steer::Steering;

/// The ethertype of the cases' frames: the first of the two reserved for local experiments.
const ETHERTYPE: [u8; 2] = [0x88, 0xb5];
/// The bytes of a frame before its pattern: the Ethernet header and the frame's number.
const HEADER: usize = 15;
/// The chunks of an end's UMEM.
pub(super) const CHUNKS: usize = 8192;
/// The UMEM of an end: [`CHUNKS`] chunks of 4096 bytes.
pub(super) const UMEM: XdpUmemConfig = XdpUmemConfig {
    chunks: 8192,
    chunk_size: XdpChunkSize::K4,
    headroom: 0,
    pages: PageSize::Base,
};
/// The frames of one burst.
pub(super) const BURST: usize = 64;
/// How long a step that needs the link waits for it.
pub(super) const SOON: Duration = Duration::from_secs(15);
/// The number of the frame an end sends to learn that the other answers: 60 bytes, and no
/// case's frame. A case numbers its frames below it.
pub(super) const HELLO: u8 = 0xee;

/// The byte at `at` of frame `n`'s pattern.
#[expect(clippy::cast_possible_truncation, reason = "a pattern byte: the low 8 bits")]
const fn pattern(n: u8, at: usize) -> u8 {
    (at as u8).wrapping_mul(31).wrapping_add(n).wrapping_mul(7) ^ (at >> 8) as u8
}

/// Writes frame `n`, of `len` bytes, into `bytes`: a broadcast Ethernet header of the cases'
/// ethertype, the number, then the pattern.
pub(super) fn write_frame(bytes: &mut [u8], n: u8, len: usize) {
    for (at, byte) in bytes.iter_mut().enumerate().take(len) {
        *byte = match at {
            0..6 => 0xff,
            6 => 0x02,
            7..12 => 0,
            12 => ETHERTYPE[0],
            13 => ETHERTYPE[1],
            14 => n,
            _ => pattern(n, at),
        };
    }
}

/// The length of frame `n`: from the shortest Ethernet frame to the longest a 1500-byte MTU
/// carries.
pub(super) const fn frame_len(n: u8) -> usize {
    60 + (n as usize * 97) % 1455
}

/// Returns the number of the cases' frame in `bytes`, or `None` for a frame that is not one of
/// the cases' (another ethertype: the port's own neighbour discovery, say).
pub(super) fn frame_number(bytes: &[u8]) -> Option<u8> {
    (bytes.get(12..14) == Some(&ETHERTYPE)).then(|| bytes.get(14).copied()).flatten()
}

/// Returns whether `bytes` is frame `n` of `len` bytes, every byte as written.
pub(super) fn is_frame(bytes: &[u8], n: u8, len: usize) -> bool {
    bytes.len() == len && bytes.starts_with(&[0xff; 6]) && bytes.iter().enumerate().skip(HEADER).all(|(at, byte)| *byte == pattern(n, at))
}

/// Keeps the calling thread on `cpu`, so that a timing is of one core.
pub(super) fn pin(cpu: u32) {
    Host.os().sched_setaffinity(None, &CpuSet::of([cpu])).expect("the thread is pinned");
}

/// Whether the interface `ifname` has carrier: its link is up at both ends.
pub(super) fn carrier(ifname: &str) -> bool {
    fs::read_to_string(format!("/sys/class/net/{ifname}/carrier")).is_ok_and(|text| text.trim() == "1")
}

/// How an end's socket is bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mode {
    /// Zero-copy asked for; copy otherwise.
    pub(super) zero_copy: bool,
    /// Bound with need-wakeup.
    pub(super) need_wakeup: bool,
    /// The busy-poll options set on the socket, and the receive side kicked on every idle turn.
    pub(super) busy_poll: bool,
}

impl Mode {
    /// The mode as the far end is told it.
    pub(super) fn words(self) -> String {
        format!("{} {} {}", if self.zero_copy { "zc" } else { "copy" }, u8::from(self.need_wakeup), u8::from(self.busy_poll))
    }
}

/// The kicks an end made, and how each kind was answered.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Kicks {
    pub(super) tx: u64,
    pub(super) tx_not_yet: u64,
    pub(super) rx: u64,
    pub(super) refused: u64,
}

/// A socket bound on one queue of the port, its UMEM, and the chunks the program holds.
pub(super) struct End {
    pub(super) umem: LibcXdpUmem,
    pub(super) rx: LibcXdpRx,
    pub(super) tx: LibcXdpTx,
    pub(super) spare: Box<Frames<CHUNKS>>,
    /// Chunks on their way back to the fill ring. Kept apart from `spare` and small: a fill
    /// takes the oldest chunks of its container and moves the rest down, so its cost grows
    /// with what the container holds.
    back_to_fill: Frames<BURST>,
    pub(super) mode: Mode,
    pub(super) kicks: Kicks,
    /// The frames put on the tx ring, and the chunks of sent frames that came back.
    sent: u64,
    back: u64,
}

/// Binds `bind` on `umem`, trying again while the queue is busy with the socket that just left.
pub(super) fn bind_soon(umem: &LibcXdpUmem, bind: &XdpBind) -> io::Result<(LibcXdpRx, LibcXdpTx)> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match Host.net().xdp_bind(umem, bind) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            answer => return answer,
        }
    }
}

/// Sets the busy-poll options the kernel's `AF_XDP` text pairs: prefer busy polling, poll for
/// 20 microseconds, 64 frames a poll.
pub(super) fn set_busy_poll(rx: &LibcXdpRx) -> io::Result<()> {
    let net = Host.net();
    net.setsockopt(rx, SockOpt::PreferBusyPoll(true))?;
    net.setsockopt(rx, SockOpt::BusyPoll(Duration::from_micros(20)))?;
    net.setsockopt(rx, SockOpt::BusyPollBudget(64))
}

impl End {
    /// A UMEM of 8192 chunks of 4096 bytes and a socket on `queue` of the interface `ifindex`
    /// in `mode`, with rings of `rings` entries, steered to by `steering`; every chunk's token
    /// in `spare`, and nothing on the fill ring.
    pub(super) fn bind(ifindex: u32, queue: u32, mode: Mode, rings: u32, steering: &Steering) -> io::Result<Self> {
        Self::bind_on(Host.net().xdp_umem(&UMEM)?, ifindex, queue, mode, rings, steering)
    }

    /// As [`bind`](Self::bind), on a UMEM of [`UMEM`]'s chunks made elsewhere.
    pub(super) fn bind_on(umem: LibcXdpUmem, ifindex: u32, queue: u32, mode: Mode, rings: u32, steering: &Steering) -> io::Result<Self> {
        let bind = XdpBind {
            rx: rings,
            tx: rings,
            fill: rings,
            completion: rings,
            mode: if mode.zero_copy { XdpMode::ZeroCopy } else { XdpMode::Copy },
            need_wakeup: mode.need_wakeup,
            ..XdpBind::new(ifindex, queue)
        };
        let (rx, tx) = bind_soon(&umem, &bind)?;
        steering.steer(queue, &rx)?;
        if mode.busy_poll {
            set_busy_poll(&rx)?;
        }
        let mut spare = Box::new(Frames::new(&umem));
        assert_eq!(umem.issue(&mut *spare), CHUNKS);
        Ok(Self {
            back_to_fill: Frames::new(&umem),
            umem,
            rx,
            tx,
            spare,
            mode,
            kicks: Kicks::default(),
            sent: 0,
            back: 0,
        })
    }

    /// Gives the fill ring up to `n` chunks of `spare`; returns how many it took.
    pub(super) fn give(&mut self, n: usize) -> usize {
        let (mut given, mut burst) = (0, Frames::<BURST>::new(&self.umem));
        while given < n {
            while burst.len() < BURST.min(n - given) {
                let Some(frame) = self.spare.pop() else { break };
                let _ = burst.push(frame);
            }
            let took = self.rx.fill(&mut burst);
            given += took;
            if took == 0 || !burst.is_empty() {
                break;
            }
        }
        while let Some(frame) = burst.pop() {
            let _ = self.spare.push(frame);
        }
        given
    }

    /// Kicks the transmit side, and counts the answer.
    pub(super) fn kick_tx(&mut self) -> io::Result<Option<()>> {
        let answer = Host.net().xdp_kick_tx(&self.tx);
        self.kicks.tx += 1;
        match &answer {
            Ok(None) => self.kicks.tx_not_yet += 1,
            Err(_) => self.kicks.refused += 1,
            Ok(Some(())) => {}
        }
        answer
    }

    /// Kicks the receive side, and counts the answer.
    pub(super) fn kick_rx(&mut self) -> io::Result<Option<()>> {
        let answer = Host.net().xdp_kick_rx(&self.rx);
        self.kicks.rx += 1;
        if answer.is_err() {
            self.kicks.refused += 1;
        }
        answer
    }

    /// Kicks the receive side where the socket asks for it, or busy-polls.
    #[inline]
    pub(super) fn wake_rx(&mut self) {
        if self.mode.busy_poll || self.rx.needs_kick() {
            let _ = self.kick_rx();
        }
    }

    /// Kicks the transmit side where the socket asks for it.
    #[inline]
    pub(super) fn wake_tx(&mut self) {
        if self.tx.needs_kick() {
            let _ = self.kick_tx();
        }
    }

    /// Puts the frames `numbers` on the tx ring, each of the length `len` gives, and kicks if
    /// the socket asks for it.
    pub(super) fn send(&mut self, numbers: impl IntoIterator<Item = u8>, len: impl Fn(u8) -> usize) {
        let mut out = Outgoing::<BURST>::new(&self.umem);
        for n in numbers {
            let mut frame = self.spare.pop().expect("a spare chunk");
            write_frame(self.umem.bytes_mut(&mut frame), n, len(n));
            out.push(frame, 0, u32::try_from(len(n)).expect("a frame's length")).expect("room in a burst");
        }
        let queued = out.len();
        assert_eq!(self.transmit(&mut out), queued, "the tx ring has room for a burst");
        self.wake_tx();
    }

    /// Puts the frames of `out` on the tx ring, as many as fit; returns how many.
    #[inline]
    pub(super) fn transmit<const N: usize>(&mut self, out: &mut Outgoing<N>) -> usize {
        let n = self.tx.transmit(out);
        self.sent += n as u64;
        n
    }

    /// Takes the chunks of sent frames back into `spare`; returns how many came. The kernel
    /// is trusted to give back each chunk once: more chunks back than frames sent would be
    /// two tokens of one chunk.
    #[inline]
    pub(super) fn reap(&mut self) -> usize {
        let n = self.tx.complete(&mut *self.spare);
        self.came_back(n);
        n
    }

    /// Counts `n` more chunks of sent frames as back.
    #[inline]
    fn came_back(&mut self, n: usize) {
        self.back += n as u64;
        assert!(self.back <= self.sent, "{} chunks of sent frames came back, where {} frames were sent", self.back, self.sent);
    }

    /// Sends `frame`'s chunk back to the fill ring at the next [`refill`](Self::refill).
    #[inline]
    pub(super) fn recycle(&mut self, frame: Frame) {
        if let Err(frame) = self.back_to_fill.push(frame) {
            let _ = self.spare.push(frame);
        }
    }

    /// Gives the fill ring the chunks of sent frames that came back, and the ones recycled.
    #[inline]
    pub(super) fn refill(&mut self) {
        let n = self.tx.complete(&mut self.back_to_fill);
        self.came_back(n);
        if !self.back_to_fill.is_empty() {
            self.rx.fill(&mut self.back_to_fill);
        }
    }

    /// Takes `want` chunks of sent frames back, kicking while the socket asks for it.
    pub(super) fn reap_all(&mut self, want: usize) {
        let (mut back, deadline) = (0, Instant::now() + SOON);
        while back < want {
            let n = self.reap();
            back += n;
            if n == 0 {
                assert!(Instant::now() < deadline, "{back} of {want} sent chunks came back in {SOON:?}");
                self.wake_tx();
            }
        }
    }

    /// Receives until `want` of the cases' frames arrived or `patience` passed, checking every
    /// byte of each against `len`; returns their numbers in order of arrival, and gives the
    /// fill ring a chunk for each frame taken. A late [`HELLO`] is passed over.
    pub(super) fn receive(&mut self, want: usize, len: impl Fn(u8) -> usize, patience: Duration) -> Vec<u8> {
        self.receive_of(want, len, patience, false)
    }

    /// Waits up to `patience` for a [`HELLO`] to arrive; the cases' frames are passed over.
    pub(super) fn hears(&mut self, patience: Duration) -> bool {
        !self.receive_of(1, |_| 60, patience, true).is_empty()
    }

    /// As [`receive`](Self::receive), of the [`HELLO`]s alone or of every other frame.
    fn receive_of(&mut self, want: usize, len: impl Fn(u8) -> usize, patience: Duration, hello: bool) -> Vec<u8> {
        let (mut got, mut numbers, deadline) = (Received::<BURST>::new(&self.umem), Vec::new(), Instant::now() + patience);
        while numbers.len() < want && Instant::now() < deadline {
            self.wake_rx();
            let arrived = self.rx.receive(&mut got);
            while let Some(frame) = got.pop() {
                let bytes = frame.bytes(&self.umem);
                if let Some(n) = frame_number(bytes)
                    && (n == HELLO) == hello
                {
                    assert!(is_frame(bytes, n, len(n)), "frame {n} arrived as {} bytes, changed, where {} were sent", bytes.len(), len(n));
                    numbers.push(n);
                }
                self.spare.push(frame.into_frame()).expect("no more chunks than the UMEM has");
            }
            // Each chunk a frame came in goes back to receive another.
            self.give(arrived);
        }
        numbers
    }
}
