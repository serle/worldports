//! `MemRing`: a completion ring simulated in memory from the contract's implementor surface
//! alone (`RingIdentity`, `RingOp::kind` and `into_parts`, `OpKind`): its slots, its fixed-file
//! table with the deferred empty-out, and the operations the bench models, each completed at the
//! next submit (a send, whose files are all memory files, with `ENOTSOCK`). Every other operation is refused with `Unsupported`, handed back.

use std::{
    collections::VecDeque,
    io::{self, ErrorKind},
    mem,
    sync::atomic::Ordering,
};

use worldports::{
    Completion, FixedFile, Group, HandBackError, Leak, NvmeCompletion, OpKind, PolledRefusal, Readiness, RecvMeta, RingConfig, RingIdentity, RingIssuer, RingOp, RingStats, Slot, SyncKind,
    Token as OpToken,
};

use crate::{Token, descriptor::Open};

/// `ECANCELED`, as a completion answers a cancelled operation.
const ECANCELED: i32 = 125;
/// `ENOENT`, as a cancel that found nothing answers.
const ENOENT: i32 = 2;
/// `ETIME`, as a timeout that fired answers.
const ETIME: i32 = 62;
/// `EAGAIN`, as a futex wait whose word had changed answers.
const EAGAIN: i32 = 11;
/// `EINVAL`.
const EINVAL: i32 = 22;
/// `ENOTSOCK`, as a send on a file that is not a socket answers.
const ENOTSOCK: i32 = 88;

/// Where a slot is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Pool,
    Lent,
    Kernel,
    Done,
}

/// One slot: its place, lend generation, length and bytes.
#[derive(Debug)]
struct SlotBook {
    place: Place,
    generation: u32,
    len: usize,
    bytes: Box<[u8]>,
}

/// One fixed-file entry.
#[derive(Debug, Default)]
struct Entry {
    /// The file it holds, while open or closing.
    file: Option<Open>,
    closing: bool,
    generation: u32,
    /// Operations naming it, in flight.
    count: u32,
}

/// One operation the bench holds: pushed, then submitted.
#[derive(Debug)]
struct Held {
    token: OpToken,
    work: Work,
    /// The entry it names.
    entry: Option<u32>,
    /// The slot it holds.
    slot: Option<u32>,
    /// The ring's own cancel from an unregister: its completion is never lent.
    own: bool,
}

/// What an operation does when the bench runs it.
#[derive(Debug, Clone, Copy)]
enum Work {
    Nop,
    Write {
        at: Option<u64>,
    },
    Read {
        at: Option<u64>,
    },
    Fsync,
    Timeout,
    Cancel {
        target: OpToken,
    },
    CancelFile,
    /// A wait on the word at this address, or one whose word had changed at its push.
    FutexWait {
        word: usize,
        changed: bool,
    },
    /// A wake of at most `n` waits on the word at this address.
    FutexWake {
        word: usize,
        n: u32,
    },
    /// Waits for bytes no peer sends: it ends only when cancelled.
    Recv,
    /// A send, a send to an address or a message send: the bench's files are all memory files,
    /// so each answers `ENOTSOCK`, as Linux does.
    Send,
}

/// A completion posted.
#[derive(Debug)]
struct Posted {
    token: OpToken,
    res: i32,
    slot: Option<u32>,
    read: bool,
}

/// The bench's completion ring.
#[derive(Debug)]
pub struct MemRing {
    token: Token,
    identity: RingIdentity,
    slots: Vec<SlotBook>,
    entries: Vec<Entry>,
    room: usize,
    /// Whether it is a polled ring, which the bench, having no drive, refuses every file.
    polled: bool,
    pushed: Vec<Held>,
    waiting: Vec<Held>,
    posted: VecDeque<Posted>,
}

impl Leak for MemRing {}

impl MemRing {
    pub(crate) const fn token(&self) -> Token {
        self.token
    }

    /// Makes a ring of `cfg`'s shape: its send slots, its submission queue's depth and its table.
    pub(crate) fn new(cfg: &RingConfig, polled: bool) -> io::Result<Self> {
        if cfg.entries == 0 {
            return Err(ErrorKind::InvalidInput.into());
        }
        let slot = |_| SlotBook {
            place: Place::Pool,
            generation: 0,
            len: 0,
            bytes: vec![0; cfg.slot_len as usize].into_boxed_slice(),
        };
        Ok(Self {
            token: Token::next(),
            identity: RingIdentity::new(),
            slots: (0..cfg.send_slots).map(slot).collect(),
            entries: (0..cfg.files).map(|_| Entry::default()).collect(),
            room: cfg.entries as usize,
            polled,
            pushed: Vec::new(),
            waiting: Vec::new(),
            posted: VecDeque::new(),
        })
    }

    pub(crate) fn register<I: RingIssuer>(&mut self, fd: Token) -> io::Result<FixedFile<I>> {
        let open = fd.with(|o| Ok(o.clone()))?;
        if self.polled {
            return Err(PolledRefusal::NoPollQueues.into());
        }
        let i = self.entries.iter().position(|e| e.file.is_none() && e.count == 0).ok_or_else(|| io::Error::from_raw_os_error(23))?;
        let e = &mut self.entries[i];
        e.file = Some(open);
        Ok(self.identity.fixed_file(u32::try_from(i).unwrap_or(u32::MAX), e.generation, None))
    }

    /// The entry `file` names, open at its generation.
    fn open<I: RingIssuer>(&self, file: &FixedFile<I>) -> io::Result<u32> {
        let (i, generation, _) = self.identity.read_fixed_file(file)?;
        match self.entries.get(i as usize) {
            Some(e) if e.file.is_some() && !e.closing && e.generation == generation => Ok(i),
            _ => Err(ErrorKind::InvalidInput.into()),
        }
    }

    /// The slot `slot` names, lent at its generation.
    fn lent<I: RingIssuer>(&self, slot: &Slot<I>) -> io::Result<u32> {
        let (i, generation) = self.identity.read_slot(slot)?;
        match self.slots.get(i as usize) {
            Some(s) if s.place == Place::Lent && s.generation == generation => Ok(i),
            _ => Err(ErrorKind::InvalidInput.into()),
        }
    }

    pub(crate) fn unregister<I: RingIssuer>(&mut self, file: FixedFile<I>) -> Result<(), HandBackError<FixedFile<I>>> {
        let i = match self.open(&file) {
            Ok(i) => i,
            Err(error) => return Err(HandBackError { error, value: file }),
        };
        let _ = self.identity.retire_fixed_file(file);
        let e = &mut self.entries[i as usize];
        e.generation = e.generation.wrapping_add(1);
        if e.count == 0 {
            e.file = None;
        } else {
            e.closing = true;
            e.count += 1;
            self.pushed.push(Held {
                token: OpToken(0),
                work: Work::CancelFile,
                entry: Some(i),
                slot: None,
                own: true,
            });
            self.submit();
        }
        Ok(())
    }

    pub(crate) fn take_slot<I: RingIssuer>(&mut self) -> Option<Slot<I>> {
        let i = self.slots.iter().position(|s| s.place == Place::Pool)?;
        let s = &mut self.slots[i];
        s.place = Place::Lent;
        s.generation = s.generation.wrapping_add(1);
        s.len = 0;
        Some(self.identity.slot(u32::try_from(i).unwrap_or(u32::MAX), s.generation))
    }

    pub(crate) fn fill<I: RingIssuer>(&mut self, slot: &Slot<I>, at: usize, bytes: &[u8], extend: bool) -> io::Result<usize> {
        let i = self.lent(slot)?;
        let s = &mut self.slots[i as usize];
        if at > s.bytes.len() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let n = bytes.len().min(s.bytes.len() - at);
        s.bytes[at..at + n].copy_from_slice(&bytes[..n]);
        s.len = if extend { s.len.max(at + n) } else { at + n };
        Ok(n)
    }

    pub(crate) fn give_back<I: RingIssuer>(&mut self, slot: Slot<I>) -> Result<(), HandBackError<Slot<I>>> {
        match self.lent(&slot) {
            Ok(i) => {
                let _ = self.identity.retire_slot(slot);
                self.slots[i as usize].place = Place::Pool;
                Ok(())
            }
            Err(error) => Err(HandBackError { error, value: slot }),
        }
    }

    pub(crate) fn stats(&self) -> RingStats {
        let count = |p| u32::try_from(self.slots.iter().filter(|s| s.place == p).count()).unwrap_or(u32::MAX);
        RingStats {
            in_flight: u32::try_from(self.pushed.len() + self.waiting.len()).unwrap_or(u32::MAX),
            lent: count(Place::Lent) + count(Place::Done),
            closing: u32::try_from(self.entries.iter().filter(|e| e.closing).count()).unwrap_or(u32::MAX),
            stuck_entries: 0,
            lost_slots: RingIdentity::lost_slots(),
            lost_fixed_files: RingIdentity::lost_fixed_files(),
            buffers: 0,
            fixed_in_flight: 0,
            unpinning: 0,
            lost_buffers: RingIdentity::lost_buffers(),
        }
    }

    pub(crate) fn group(&self) -> Group {
        self.identity.group(0)
    }

    /// Checks `op` and reads what the bench needs of it, changing nothing.
    fn check<I: RingIssuer>(&self, op: &RingOp<'_, I>) -> io::Result<(Work, Option<u32>, Option<u32>)> {
        if self.polled && !matches!(op.kind(), OpKind::Nop) {
            return Err(PolledRefusal::Operation.into());
        }
        Ok(match *op.kind() {
            OpKind::Nop => (Work::Nop, None, None),
            OpKind::Write { file, offset, ref slot, .. } => (Work::Write { at: offset }, Some(self.open(file)?), Some(self.lent(slot)?)),
            OpKind::Read { file, offset, ref slot, .. } => (Work::Read { at: offset }, Some(self.open(file)?), Some(self.lent(slot)?)),
            OpKind::Fsync {
                file,
                kind: SyncKind::All | SyncKind::Data,
                ..
            } => (Work::Fsync, Some(self.open(file)?), None),
            OpKind::Timeout { .. } => (Work::Timeout, None, None),
            OpKind::FutexWait { word, expected, .. } => {
                let work = Work::FutexWait {
                    word: word.as_ptr().addr(),
                    changed: word.load(Ordering::Acquire) != expected,
                };
                (work, None, None)
            }
            OpKind::FutexWake { word, n, .. } => (Work::FutexWake { word: word.as_ptr().addr(), n }, None, None),
            OpKind::Cancel { target, .. } => (Work::Cancel { target }, None, None),
            OpKind::CancelFixedFile { file, .. } => (Work::CancelFile, Some(self.open(file)?), None),
            OpKind::Send { file, ref slot, .. } => (Work::Send, Some(self.open(file)?), Some(self.lent(slot)?)),
            OpKind::Recv { file, group, .. } | OpKind::RecvMsg { file, group, .. } => {
                self.identity.read_group(group)?;
                (Work::Recv, Some(self.open(file)?), None)
            }
            _ => return Err(ErrorKind::Unsupported.into()),
        })
    }

    pub(crate) fn push<'f, I: RingIssuer, const N: usize>(&mut self, ops: [RingOp<'f, I>; N]) -> Result<(), HandBackError<[RingOp<'f, I>; N]>> {
        let refuse = |error: io::Error, ops| Err(HandBackError { error, value: ops });
        if N > 1 && ops.iter().any(RingOp::multishot) {
            return refuse(ErrorKind::InvalidInput.into(), ops);
        }
        if self.pushed.len() + N > self.room {
            return refuse(ErrorKind::ResourceBusy.into(), ops);
        }
        let mut checked = Vec::with_capacity(N);
        for op in &ops {
            match self.check(op) {
                Ok(c) => checked.push(c),
                Err(error) => return refuse(error, ops),
            }
        }
        let mut slots: Vec<u32> = checked.iter().filter_map(|c| c.2).collect();
        slots.sort_unstable();
        if slots.windows(2).any(|w| w[0] == w[1]) {
            return refuse(ErrorKind::InvalidInput.into(), ops);
        }
        for (op, (work, entry, slot)) in ops.into_iter().zip(checked) {
            let token = op.token();
            if let Some(s) = op.into_slot() {
                let _ = self.identity.retire_slot(s);
            }
            if let Some(i) = slot {
                self.slots[i as usize].place = Place::Kernel;
            }
            if let Some(i) = entry {
                self.entries[i as usize].count += 1;
            }
            self.pushed.push(Held { token, work, entry, slot, own: false });
        }
        Ok(())
    }

    /// Hands the bench everything pushed: each runs now, but a receive, which waits.
    pub(crate) fn submit(&mut self) -> u32 {
        let n = u32::try_from(self.pushed.len()).unwrap_or(u32::MAX);
        for held in mem::take(&mut self.pushed) {
            self.run(held);
        }
        n
    }

    /// Runs one operation, posting its completion and those of what it cancels.
    fn run(&mut self, held: Held) {
        let res = match held.work {
            Work::Recv | Work::FutexWait { changed: false, .. } => {
                self.waiting.push(held);
                return;
            }
            Work::FutexWait { changed: true, .. } => -EAGAIN,
            Work::FutexWake { word, n } => self.wake(word, n),
            Work::Nop | Work::Fsync => 0,
            Work::Send => -ENOTSOCK,
            Work::Timeout => -ETIME,
            Work::Write { at } | Work::Read { at } => self.transfer(&held, at),
            Work::Cancel { target } => self.cancel(|h| h.token == target),
            Work::CancelFile => {
                let entry = held.entry;
                self.cancel(|h| h.entry == entry);
                0
            }
        };
        self.post(held, res);
    }

    /// Moves a write's or a read's bytes between its slot and its entry's file.
    fn transfer(&mut self, held: &Held, at: Option<u64>) -> i32 {
        let (Some(i), Some(s)) = (held.entry, held.slot) else { return -EINVAL };
        let Some(Open::Anon(bytes)) = self.entries[i as usize].file.clone() else { return -EINVAL };
        let mut file = bytes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let at = usize::try_from(at.unwrap_or(0)).unwrap_or(usize::MAX);
        let slot = &mut self.slots[s as usize];
        let n = if matches!(held.work, Work::Write { .. }) {
            let end = at + slot.len;
            if file.len() < end {
                file.resize(end, 0);
            }
            file[at..end].copy_from_slice(&slot.bytes[..slot.len]);
            slot.len
        } else {
            let n = file.len().saturating_sub(at).min(slot.bytes.len());
            slot.bytes[..n].copy_from_slice(&file[at..at + n]);
            slot.len = n;
            n
        };
        i32::try_from(n).unwrap_or(i32::MAX)
    }

    /// Ends the first `n` futex waits on `word` with a wake: how many.
    fn wake(&mut self, word: usize, n: u32) -> i32 {
        let mut woken = 0;
        while woken < n
            && let Some(at) = self.waiting.iter().position(|h| matches!(h.work, Work::FutexWait { word: w, .. } if w == word))
        {
            let held = self.waiting.remove(at);
            self.post(held, 0);
            woken += 1;
        }
        i32::try_from(woken).unwrap_or(i32::MAX)
    }

    /// Ends every waiting operation `matches` picks with `ECANCELED`: how many.
    fn cancel(&mut self, matches: impl Fn(&Held) -> bool) -> i32 {
        let (gone, kept) = mem::take(&mut self.waiting).into_iter().partition::<Vec<_>, _>(|h| matches(h));
        self.waiting = kept;
        let n = gone.len();
        for held in gone {
            self.post(held, -ECANCELED);
        }
        if n == 0 { -ENOENT } else { i32::try_from(n).unwrap_or(i32::MAX) }
    }

    /// Posts `held`'s completion: its slot done, its entry counting it no more, and emptied if
    /// it was closing and nothing else names it.
    fn post(&mut self, held: Held, res: i32) {
        if let Some(i) = held.slot {
            self.slots[i as usize].place = Place::Done;
        }
        if let Some(i) = held.entry {
            let e = &mut self.entries[i as usize];
            e.count -= 1;
            if e.closing && e.count == 0 {
                e.closing = false;
                e.file = None;
            }
        }
        if !held.own {
            let read = matches!(held.work, Work::Read { .. });
            self.posted.push_back(Posted {
                token: held.token,
                res,
                slot: held.slot,
                read,
            });
        }
    }

    pub(crate) fn next(&mut self) -> Option<MemCompletion<'_>> {
        let posted = self.posted.pop_front()?;
        Some(MemCompletion { ring: self, posted })
    }

    pub(crate) fn ready(&self) -> usize {
        self.posted.len()
    }
}

/// One completion of a [`MemRing`], lent until dropped.
#[derive(Debug)]
pub struct MemCompletion<'r> {
    ring: &'r mut MemRing,
    posted: Posted,
}

impl<I: RingIssuer> Completion<I> for MemCompletion<'_> {
    fn token(&self) -> OpToken {
        self.posted.token
    }

    fn result(&self) -> io::Result<usize> {
        match usize::try_from(self.posted.res) {
            Ok(n) => Ok(n),
            Err(_) if self.posted.res == -ETIME => Err(ErrorKind::TimedOut.into()),
            Err(_) => Err(io::Error::from_raw_os_error(-self.posted.res)),
        }
    }

    fn bytes(&self) -> &[u8] {
        match (self.posted.read, self.posted.slot, usize::try_from(self.posted.res)) {
            (true, Some(i), Ok(n)) => &self.ring.slots[i as usize].bytes[..n],
            _ => &[],
        }
    }

    fn meta(&self) -> Option<&RecvMeta> {
        None
    }

    fn readiness(&self) -> Option<Readiness> {
        None
    }

    fn nvme(&self) -> Option<NvmeCompletion> {
        None
    }

    fn more(&self) -> bool {
        false
    }

    fn no_buffers(&self) -> bool {
        false
    }

    fn take_slot(&mut self) -> Option<Slot<I>> {
        let i = self.posted.slot.take()?;
        let s = &mut self.ring.slots[i as usize];
        s.place = Place::Lent;
        s.generation = s.generation.wrapping_add(1);
        Some(self.ring.identity.slot(i, s.generation))
    }

    fn take_fixed_file(&mut self) -> Option<FixedFile<I>> {
        None
    }
}

impl Drop for MemCompletion<'_> {
    fn drop(&mut self) {
        if let Some(i) = self.posted.slot.take() {
            self.ring.slots[i as usize].place = Place::Pool;
        }
    }
}
