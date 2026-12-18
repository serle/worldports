//! The ring's books: where each slot is and its lend generation, each fixed-file entry's state,
//! generation and count of operations naming it, and each operation in flight. Pure logic, no
//! memory and no system call, so Miri and the loom models run it as the ring does.
//!
//! The rules are `ring_loan`'s: a slot is in exactly one place, checked by its state and its lend
//! generation at every use; an entry an operation names is never emptied; an unregistered entry
//! with operations still naming it is closing, and its linked operations not yet ended are
//! watched until each has.

use core::fmt;
use std::{boxed::Box, vec, vec::Vec};

use worldports::IpFamily;

/// Why the books refused a claim or a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refusal {
    /// The slot is not lent at the claim's generation: given back, pushed, or lent again since.
    #[error("the slot is not lent at this claim's generation")]
    StaleSlot,
    /// The fixed file was unregistered since the claim was made.
    #[error("the fixed file was given up: its entry is not open at this claim's generation")]
    StaleFile,
    /// One slot named twice in one chain.
    #[error("a chain names one slot twice")]
    RepeatedSlot,
    /// An offset or a length past the slot's end.
    #[error("past the slot's end")]
    PastEnd,
}

/// Where a slot is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// In receive pool `group`, published to the kernel, which may pick it for a message.
    Pool(u16),
    /// In the send pool.
    Send,
    /// Lent to the program as a claim.
    Lent,
    /// The kernel's: named by an operation in flight.
    Kernel,
    /// Done: completed, and lent to the program by a completion not yet dropped.
    Done,
}

/// No receive pool: a slot that never left one.
pub(crate) const NO_GROUP: u16 = u16::MAX;

/// One slot's books.
#[derive(Clone, Copy, Debug)]
struct SlotBook {
    place: Place,
    generation: u32,
    /// The receive pool it last left, or [`NO_GROUP`].
    home: u16,
    /// The bytes the program set.
    len: u32,
}

/// A receive pool's books: how many slots it holds published, and how many it should.
#[derive(Clone, Copy, Debug)]
struct PoolBook {
    target: u32,
    held: u32,
}

/// Where a returned slot goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Return {
    /// Published to receive pool `group`.
    Pool(u16),
    /// Back to the send pool.
    Send,
}

/// A fixed-file entry's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// No file.
    Empty,
    /// A registered file.
    Open,
    /// Unregistered, still holding its file while operations name it (or while the kernel
    /// refuses to empty it: `stuck`).
    Closing {
        /// The kernel refused the empty-out: kept until the ring drops.
        stuck: bool,
    },
}

/// One fixed-file entry's books.
#[derive(Clone, Copy, Debug)]
struct FileBook {
    entry: Entry,
    generation: u32,
    /// Operations pushed naming it and not finally completed, the ring's own cancels included.
    count: u32,
    /// Linked operations naming it, not ended, watched since its unregister.
    watched: u32,
    /// The ring's own cancel of it is in flight.
    cancelling: bool,
    /// The ring's own cancel is owed: the submission queue had no room.
    owed: bool,
    /// The ring's own cancel completed with a watched link not ended and no other completion
    /// since it was pushed: it waits for one before it is pushed again.
    parked: bool,
    /// The count of other completions reaped when the ring's cancel was last pushed.
    cancel_at: u64,
    /// The character device it holds.
    rdev: Option<u64>,
    /// The NVMe namespace id of the device it holds, when it is a namespace device.
    nsid: Option<u32>,
    /// The IP family of the socket it holds, when it holds one.
    family: Option<IpFamily>,
}

impl FileBook {
    const EMPTY: Self = Self {
        entry: Entry::Empty,
        generation: 0,
        count: 0,
        watched: 0,
        cancelling: false,
        owed: false,
        parked: false,
        cancel_at: 0,
        rdev: None,
        nsid: None,
        family: None,
    };
}

/// What an unregister leaves for the ring to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unregistered {
    /// Nothing names the entry: empty it now.
    EmptyNow,
    /// Operations name it: it is closing; push the ring's cancel of it.
    Cancel,
}

/// What the end of an operation naming an entry leaves for the ring to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// Nothing.
    Nothing,
    /// The closing entry is named no more: empty it.
    EmptyNow,
}

/// Who an operation is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The program, with its token.
    Program(u64),
    /// The ring's own cancel of entry `file`, from an unregister.
    Recancel,
    /// The ring's own cancel of everything, from its drop.
    CancelAll,
}

/// How an operation's completion reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tag {
    /// A result and nothing more.
    Plain,
    /// A receive: its bytes are in the slot the kernel picked.
    Recv,
    /// A message receive: its bytes are in the slot the kernel picked, and what arrived beside
    /// them in its scratch.
    RecvMsg,
    /// A read: its bytes are in its slot.
    Read,
    /// An accept: its result is the entry the kernel filled.
    Accept,
    /// A poll: its result is the readiness.
    Poll,
    /// A timeout: `ETIME` is its firing.
    Timeout,
    /// An NVMe command: the completion's extra words are its result.
    Nvme,
    /// An NVMe command that moves its slot's bytes: a read's are the slot's.
    NvmeRead,
    /// A zero-copy receive: its bytes are a piece of a queue's area, lent until refilled.
    RecvZc,
}

/// One operation in flight.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OpBook {
    /// Who completes it.
    pub(crate) owner: Owner,
    /// How its completion reads.
    pub(crate) tag: Tag,
    /// The slot it holds.
    pub(crate) slot: Option<u32>,
    /// The entry it names.
    pub(crate) file: Option<u32>,
    /// The receive pool it picks from, or a zero-copy receive's queue (by index), whose
    /// completions never carry a picked buffer.
    pub(crate) group: Option<u16>,
    /// Completes more than once.
    pub(crate) multishot: bool,
    /// The second or later operation of a chain: issued only once the one before completes.
    pub(crate) linked: bool,
    watched: bool,
    generation: u32,
}

impl OpBook {
    /// An operation for `owner` holding and naming nothing.
    pub(crate) const fn new(owner: Owner) -> Self {
        Self {
            owner,
            tag: Tag::Plain,
            slot: None,
            file: None,
            group: None,
            multishot: false,
            linked: false,
            watched: false,
            generation: 0,
        }
    }
}

/// The ring's books.
pub(crate) struct Ledger {
    slots: Vec<SlotBook>,
    send: Vec<u32>,
    pools: Vec<PoolBook>,
    files: Box<[FileBook]>,
    /// The entries the ring registers into: `0..ring_files`; the kernel's accepts take the rest.
    ring_files: u32,
    ops: Box<[Option<OpBook>]>,
    vacant_ops: Vec<u32>,
    op_generations: Box<[u32]>,
    lent: u32,
    closing: u32,
    stuck: u32,
    /// The entries whose cancel is owed.
    owed: u32,
    /// The entries whose cancel is parked.
    parked: u32,
    /// The completions reaped that were not the ring's own cancels of an entry.
    progress: u64,
}

impl fmt::Debug for Ledger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ledger")
            .field("slots", &self.slots.len())
            .field("in_flight", &self.in_flight())
            .field("lent", &self.lent)
            .field("closing", &self.closing)
            .finish_non_exhaustive()
    }
}

impl Ledger {
    /// Books for `send` send slots, no receive pool yet, `files` entries for the ring and as many
    /// for the kernel, and at most `ops` operations in flight.
    pub(crate) fn new(send: u32, files: u32, ops: u32) -> Self {
        let mut ledger = Self {
            slots: Vec::new(),
            send: Vec::new(),
            pools: Vec::new(),
            files: vec![FileBook::EMPTY; files as usize * 2].into_boxed_slice(),
            ring_files: files,
            ops: vec![None; ops as usize].into_boxed_slice(),
            vacant_ops: (0..ops).rev().collect(),
            op_generations: vec![0; ops as usize].into_boxed_slice(),
            lent: 0,
            closing: 0,
            stuck: 0,
            parked: 0,
            progress: 0,
            owed: 0,
        };
        ledger.add_slots(send, Place::Send);
        ledger
    }

    /// Adds `n` slots to the send pool.
    pub(crate) fn add_send(&mut self, n: u32) {
        self.add_slots(n, Place::Send);
    }

    /// Adds `n` slots in `place`, and returns the first's index.
    fn add_slots(&mut self, n: u32, place: Place) -> u32 {
        let first = self.slot_count();
        self.slots.reserve(n as usize);
        self.send.reserve(n as usize);
        for i in first..first + n {
            self.slots.push(SlotBook {
                place,
                generation: 0,
                home: NO_GROUP,
                len: 0,
            });
            if place == Place::Send {
                self.send.push(i);
            }
        }
        first
    }

    /// Adds receive pool `group` of `n` new slots, each published to the kernel; returns the
    /// first slot's index. The pools are numbered in the order they are added.
    pub(crate) fn add_pool(&mut self, n: u32) -> (u16, u32) {
        let group = u16::try_from(self.pools.len()).unwrap_or(NO_GROUP);
        self.pools.push(PoolBook { target: n, held: n });
        (group, self.add_slots(n, Place::Pool(group)))
    }

    /// Returns how many slots there are.
    pub(crate) fn slot_count(&self) -> u32 {
        u32::try_from(self.slots.len()).unwrap_or(u32::MAX)
    }

    /// Returns how many operations are in flight.
    pub(crate) fn in_flight(&self) -> u32 {
        u32::try_from(self.ops.len() - self.vacant_ops.len()).unwrap_or(u32::MAX)
    }

    /// Returns the slots the program holds, the entries closing and the stuck ones.
    pub(crate) const fn counts(&self) -> (u32, u32, u32) {
        (self.lent, self.closing, self.stuck)
    }

    // ------------------------------------------------------------------ slots

    /// Lends a send slot: its index and new generation; `None` when every one is out.
    pub(crate) fn lend(&mut self) -> Option<(u32, u32)> {
        let i = self.send.pop()?;
        Some((i, self.relend(i)))
    }

    /// Moves slot `i` to the program as a new lend, empty, and returns its generation.
    fn relend(&mut self, i: u32) -> u32 {
        let s = &mut self.slots[i as usize];
        s.place = Place::Lent;
        s.generation = s.generation.wrapping_add(1);
        s.len = 0;
        self.lent += 1;
        s.generation
    }

    /// Checks that slot `i` is lent at generation `generation`.
    #[inline]
    pub(crate) fn check_lent(&self, i: u32, generation: u32) -> Result<(), Refusal> {
        match self.slots.get(i as usize) {
            Some(s) if s.place == Place::Lent && s.generation == generation => Ok(()),
            _ => Err(Refusal::StaleSlot),
        }
    }

    /// Returns lent slot `i`'s length.
    #[inline]
    pub(crate) fn len(&self, i: u32) -> u32 {
        self.slots[i as usize].len
    }

    /// Sets slot `i`'s length to `len`, at most `slot_len`.
    #[inline]
    pub(crate) fn set_len(&mut self, i: u32, len: usize, slot_len: u32) -> Result<(), Refusal> {
        let len = u32::try_from(len).ok().filter(|&n| n <= slot_len).ok_or(Refusal::PastEnd)?;
        self.slots[i as usize].len = len;
        Ok(())
    }

    /// Takes lent slot `i` (claim checked) back from the program, and returns where it goes.
    pub(crate) fn give_back(&mut self, i: u32, generation: u32) -> Result<Return, Refusal> {
        self.check_lent(i, generation)?;
        self.lent -= 1;
        Ok(self.home(i))
    }

    /// Returns slot `i`, done or given back, to a pool: the receive pool it last left if that one
    /// is short, else the setup's if it is short, else the send pool. A receive pool's return is
    /// published by the ring.
    fn home(&mut self, i: u32) -> Return {
        let last = self.slots[i as usize].home;
        let short = |p: &PoolBook| p.held < p.target;
        let to = if self.pools.get(usize::from(last)).is_some_and(short) {
            Return::Pool(last)
        } else if self.pools.first().is_some_and(short) {
            Return::Pool(0)
        } else {
            Return::Send
        };
        let s = &mut self.slots[i as usize];
        match to {
            Return::Pool(g) => {
                s.place = Place::Pool(g);
                self.pools[usize::from(g)].held += 1;
            }
            Return::Send => {
                s.place = Place::Send;
                self.send.push(i);
            }
        }
        to
    }

    /// Checks every slot of a chain before any moves: each lent at its claim's generation, and
    /// no index twice.
    pub(crate) fn check_chain(&self, slots: &[(u32, u32)]) -> Result<(), Refusal> {
        for (n, &(i, generation)) in slots.iter().enumerate() {
            self.check_lent(i, generation)?;
            if slots[..n].iter().any(|&(j, _)| j == i) {
                return Err(Refusal::RepeatedSlot);
            }
        }
        Ok(())
    }

    /// Hands lent slot `i` (checked) to the kernel.
    #[inline]
    pub(crate) fn give_to_kernel(&mut self, i: u32) {
        debug_assert_eq!(self.slots[i as usize].place, Place::Lent, "only a checked slot goes to the kernel");
        self.slots[i as usize].place = Place::Kernel;
        self.lent -= 1;
    }

    /// Takes slot `i` back from the kernel at its operation's final completion: done, lent to
    /// the completion.
    #[inline]
    pub(crate) fn take_from_kernel(&mut self, i: u32) {
        debug_assert_eq!(self.slots[i as usize].place, Place::Kernel, "an operation's slot is the kernel's until it ends");
        self.slots[i as usize].place = Place::Done;
        self.lent += 1;
    }

    /// Takes slot `i` the kernel picked from receive pool `group` for a message of `len` bytes,
    /// at most `slot_len`: done, lent to the completion. `None` when the slot was not in that
    /// pool, which a kernel keeping its promises never answers.
    pub(crate) fn picked(&mut self, group: u16, i: u32, len: u32, slot_len: u32) -> Option<()> {
        let s = self.slots.get_mut(i as usize).filter(|s| s.place == Place::Pool(group))?;
        s.place = Place::Done;
        s.home = group;
        s.len = len.min(slot_len);
        self.pools[usize::from(group)].held -= 1;
        self.lent += 1;
        Some(())
    }

    /// Returns done slot `i` when its completion drops without taking it.
    pub(crate) fn release(&mut self, i: u32) -> Return {
        debug_assert_eq!(self.slots[i as usize].place, Place::Done, "only a completion's slot is released");
        self.lent -= 1;
        self.home(i)
    }

    /// Lends done slot `i` to the program as a claim (`Completion::take_slot`), keeping its bytes;
    /// returns its new generation.
    pub(crate) fn take(&mut self, i: u32) -> u32 {
        debug_assert_eq!(self.slots[i as usize].place, Place::Done, "only a completion's slot is taken");
        let s = &mut self.slots[i as usize];
        s.place = Place::Lent;
        s.generation = s.generation.wrapping_add(1);
        s.generation
    }

    /// Returns where slot `i` is.
    #[cfg(test)]
    pub(crate) fn place(&self, i: u32) -> Place {
        self.slots[i as usize].place
    }

    // ------------------------------------------------------------------ fixed files

    /// Returns an empty entry of the ring's range that no operation names, if any.
    pub(crate) fn vacant_entry(&self) -> Option<u32> {
        (0..self.ring_files).find(|&i| {
            let f = &self.files[i as usize];
            f.entry == Entry::Empty && f.count == 0
        })
    }

    /// Records entry `i` filled with a file of device `rdev` (by the ring's register, or by the
    /// kernel's accept): returns its generation.
    pub(crate) fn opened(&mut self, i: u32, rdev: Option<u64>) -> u32 {
        let f = &mut self.files[i as usize];
        f.entry = Entry::Open;
        f.rdev = rdev;
        f.nsid = None;
        f.family = None;
        f.generation
    }

    /// Records that open entry `i` holds a socket of IP family `family`.
    pub(crate) fn set_family(&mut self, i: u32, family: Option<IpFamily>) {
        self.files[i as usize].family = family;
    }

    /// Returns the IP family of the socket entry `i` holds.
    pub(crate) fn family(&self, i: u32) -> Option<IpFamily> {
        self.files[i as usize].family
    }

    /// Records that open entry `i` holds NVMe namespace `nsid`'s device.
    pub(crate) fn set_nsid(&mut self, i: u32, nsid: u32) {
        self.files[i as usize].nsid = Some(nsid);
    }

    /// Returns the NVMe namespace id of entry `i`'s device.
    pub(crate) fn nsid(&self, i: u32) -> Option<u32> {
        self.files[i as usize].nsid
    }

    /// Whether entry `i` is in the kernel's accept range.
    pub(crate) const fn in_kernel_range(&self, i: u32) -> bool {
        i >= self.ring_files && (i as usize) < self.files.len()
    }

    /// Records entry `i` filled by the kernel's accept, and returns its generation; `None` for an
    /// entry outside the kernel's range or not empty, which a kernel keeping its promises never
    /// fills.
    pub(crate) fn accepted(&mut self, i: u32) -> Option<u32> {
        if !self.in_kernel_range(i) || self.files[i as usize].entry != Entry::Empty {
            return None;
        }
        Some(self.opened(i, None))
    }

    /// Finds the operation in flight the program pushed with `token`: its `user_data`.
    pub(crate) fn find(&self, token: u64) -> Option<u64> {
        self.ops.iter().enumerate().find_map(|(k, op)| {
            let op = op.as_ref().filter(|op| op.owner == Owner::Program(token))?;
            Some(u64::try_from(k).ok()? | (u64::from(op.generation) << 32))
        })
    }

    /// Checks that entry `i` is open at generation `generation`.
    #[inline]
    pub(crate) fn check_open(&self, i: u32, generation: u32) -> Result<(), Refusal> {
        match self.files.get(i as usize) {
            Some(f) if f.entry == Entry::Open && f.generation == generation => Ok(()),
            _ => Err(Refusal::StaleFile),
        }
    }

    /// Returns entry `i`'s device number.
    pub(crate) fn rdev(&self, i: u32) -> Option<u64> {
        self.files[i as usize].rdev
    }

    /// Gives entry `i` (claim checked) up: every copy of its claim is stale from here on. Empty
    /// it now when nothing names it; else it is closing, its linked operations not yet ended are
    /// watched, and the ring pushes its cancel.
    pub(crate) fn unregister(&mut self, i: u32, generation: u32) -> Result<Unregistered, Refusal> {
        self.check_open(i, generation)?;
        let f = &mut self.files[i as usize];
        f.generation = f.generation.wrapping_add(1);
        if f.count == 0 {
            return Ok(Unregistered::EmptyNow);
        }
        f.entry = Entry::Closing { stuck: false };
        self.closing += 1;
        let mut watched = 0;
        for op in self.ops.iter_mut().flatten() {
            if op.linked && op.file == Some(i) {
                op.watched = true;
                watched += 1;
            }
        }
        self.files[i as usize].watched = watched;
        Ok(Unregistered::Cancel)
    }

    /// Records entry `i` emptied (`emptied` true) or its empty-out refused, which keeps it
    /// closing, stuck, with its file.
    pub(crate) fn empty(&mut self, i: u32, emptied: bool) {
        let f = &mut self.files[i as usize];
        let was_closing = matches!(f.entry, Entry::Closing { .. });
        if emptied {
            if was_closing {
                self.closing -= 1;
            }
            if f.entry == (Entry::Closing { stuck: true }) {
                self.stuck -= 1;
            }
            f.entry = Entry::Empty;
            if f.parked {
                f.parked = false;
                self.parked -= 1;
            }
            f.rdev = None;
            f.nsid = None;
            f.family = None;
        } else if f.entry != (Entry::Closing { stuck: true }) {
            if !was_closing {
                self.closing += 1;
            }
            f.entry = Entry::Closing { stuck: true };
            self.stuck += 1;
        }
    }

    /// Whether closing entry `i` still has a watched link not ended: its re-cancel repeats.
    pub(crate) fn recancels(&self, i: u32) -> bool {
        let f = &self.files[i as usize];
        matches!(f.entry, Entry::Closing { .. }) && f.watched > 0
    }

    /// Records the ring's cancel of entry `i` owed (no room to push it), or no longer owed.
    pub(crate) fn owe_cancel(&mut self, i: u32, owed: bool) {
        let f = &mut self.files[i as usize];
        if f.owed != owed {
            f.owed = owed;
            if owed { self.owed += 1 } else { self.owed -= 1 }
        }
    }

    /// Returns an entry whose cancel is owed, if any: at once when none is.
    #[inline]
    pub(crate) fn owed_cancel(&self) -> Option<u32> {
        if self.owed == 0 {
            return None;
        }
        self.files.iter().position(|f| f.owed).and_then(|i| u32::try_from(i).ok())
    }

    /// Records a completion reaped that was not the ring's own cancel of an entry: progress,
    /// after which a parked cancel may be pushed again.
    pub(crate) const fn progressed(&mut self) {
        self.progress = self.progress.wrapping_add(1);
    }

    /// Whether another completion was reaped since the ring's cancel of entry `i` was pushed.
    pub(crate) fn progressed_since_cancel(&self, i: u32) -> bool {
        self.progress != self.files[i as usize].cancel_at
    }

    /// Parks the ring's cancel of entry `i`, which completed with nothing reaped since its push:
    /// it is pushed again only after another completion is reaped.
    pub(crate) fn park(&mut self, i: u32) {
        let f = &mut self.files[i as usize];
        if !f.parked {
            f.parked = true;
            self.parked += 1;
        }
    }

    /// Takes an entry whose cancel is parked, if any: at once when none is.
    #[inline]
    pub(crate) fn unpark(&mut self) -> Option<u32> {
        if self.parked == 0 {
            return None;
        }
        let i = self.files.iter().position(|f| f.parked)?;
        self.files[i].parked = false;
        self.parked -= 1;
        u32::try_from(i).ok()
    }

    /// Whether the ring's cancel of entry `i` is in flight.
    pub(crate) fn cancelling(&self, i: u32) -> bool {
        self.files[i as usize].cancelling
    }

    // ------------------------------------------------------------------ operations

    /// Whether `n` more operations fit.
    pub(crate) fn room_for(&self, n: usize) -> bool {
        self.vacant_ops.len() >= n
    }

    /// Records operation `op` in flight (room checked): it holds its slot, its entry counts it,
    /// and a recancel is marked in flight. Returns its `user_data`.
    pub(crate) fn begin(&mut self, mut op: OpBook) -> u64 {
        let k = self.vacant_ops.pop().unwrap_or_else(|| unreachable!("`room_for` was checked"));
        if let Some(i) = op.slot {
            self.give_to_kernel(i);
        }
        if let Some(i) = op.file {
            let f = &mut self.files[i as usize];
            f.count += 1;
            if op.owner == Owner::Recancel {
                f.cancelling = true;
                f.cancel_at = self.progress;
            }
        }
        let generation = self.op_generations[k as usize].wrapping_add(1);
        self.op_generations[k as usize] = generation;
        op.generation = generation;
        op.watched = false;
        self.ops[k as usize] = Some(op);
        u64::from(k) | (u64::from(generation) << 32)
    }

    /// Returns the operation `user_data` names, if it is in flight.
    pub(crate) fn op(&self, user_data: u64) -> Option<&OpBook> {
        let (k, generation) = split(user_data);
        self.ops.get(k as usize)?.as_ref().filter(|op| op.generation == generation)
    }

    /// Ends operation `user_data` at its final completion: its slot is done, its entry counts it
    /// no more. Returns it, and what its entry needs.
    pub(crate) fn end(&mut self, user_data: u64) -> Option<(OpBook, Ended)> {
        let (k, generation) = split(user_data);
        let op = self.ops.get_mut(k as usize)?.take_if(|op| op.generation == generation)?;
        self.vacant_ops.push(k);
        if let Some(i) = op.slot {
            self.take_from_kernel(i);
        }
        let mut ended = Ended::Nothing;
        if let Some(i) = op.file {
            let f = &mut self.files[i as usize];
            f.count -= 1;
            if op.watched {
                f.watched -= 1;
            }
            if op.owner == Owner::Recancel {
                f.cancelling = false;
            }
            if f.entry == (Entry::Closing { stuck: false }) && f.count == 0 {
                ended = Ended::EmptyNow;
            }
        }
        Some((op, ended))
    }
}

/// A `user_data`'s operation index and generation.
const fn split(user_data: u64) -> (u32, u32) {
    ((user_data & 0xffff_ffff) as u32, (user_data >> 32) as u32)
}

#[cfg(test)]
mod tests;
