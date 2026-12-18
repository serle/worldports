//! Library calls: a call a library declares, made as a world call (`w.call::<post_send>(qp)`).

use core::{cell::Cell, ffi::c_int, fmt, mem, num::NonZeroI32, ptr, str};
use std::{ptr::NonNull, thread};

use super::{
    Call, CallEnd, LibraryCalls, NO_CODE, Site, TypedCall, Verdict, World, errno,
    site::{At, Leave},
    typed_call::{Code, asking, same},
};

/// What a library call is made on, as something an observer can tell apart.
///
/// A call is made on **one** handle: the thing whose lifetime the call belongs to. A C function
/// that takes a second thing is still a call on one of them, and the other is an ordinary
/// argument, given in [`args`](PreparedCall::args). A stream made in a context is the example:
/// `stream_write(context, stream, bytes)` belongs to the stream, which is created, written and
/// destroyed, so the stream is the handle and the context is an argument; `stream_create(context)`
/// has no stream yet, so there the context is the handle. An observer pairs and counts calls by
/// the one number, and reads the rest as text.
///
/// ```
/// # use std::{ffi::c_int, num::NonZeroI32};
/// # use worldports::{ByCode, Call, Code, LibraryCall, prelude::*};
/// # pub enum StreamWrite {}
/// # impl Call for StreamWrite { const ENTRY: &'static str = "gpu.stream_write"; }
/// # impl LibraryCall for StreamWrite {
/// #     type Handle = u64;
/// #     type Returned = c_int;
/// #     type Fails = ByCode;
/// #     const CODES: &'static [Code] = &[("ENOMEM", NonZeroI32::new(12).unwrap())];
/// #     const MAY_WAIT: bool = false;
/// #     const MOVES_OWNERSHIP: bool = false;
/// # }
/// # fn stream_write(_context: u64, _stream: u64, _bytes: usize) -> c_int { 0 }
/// fn write<W: World>(w: &W, context: u64, stream: u64, bytes: usize) -> c_int {
///     w.call::<StreamWrite>(stream) // the handle: the stream the write belongs to
///         .args(format_args!("context {context:#x}, {bytes} bytes")) // the context: an argument
///         .run(|| stream_write(context, stream, bytes))
/// }
/// ```
///
/// A library may write its own handle type and implement `Handle` for it: a newtype over its
/// stream's pointer, say, whose `number` is the address.
///
/// Mark your own `number` `#[inline(always)]`: without it a burst costs instructions at
/// `opt-level` 1.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not say what a library call is made on",
    note = "a raw pointer, a `NonNull`, an `i32`, `u16`, `u32`, `u64` or `usize`, or `()` does; implement `Handle` for a type of your own"
)]
pub trait Handle {
    /// Returns the handle as a plain number, or `None` for a call made on nothing.
    fn number(self) -> Option<u64>;
}
impl<T> Handle for *mut T {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self.addr() as u64)
    }
}
impl<T> Handle for *const T {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self.addr() as u64)
    }
}
impl<T> Handle for NonNull<T> {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self.addr().get() as u64)
    }
}
/// A descriptor, or a device's index. A negative one is told as its 32 bits.
impl Handle for i32 {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self.cast_unsigned().into())
    }
}
impl Handle for usize {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self as u64)
    }
}
impl Handle for u16 {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self.into())
    }
}
impl Handle for u32 {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self.into())
    }
}
impl Handle for u64 {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        Some(self)
    }
}
impl Handle for () {
    #[inline(always)]
    fn number(self) -> Option<u64> {
        None
    }
}

/// How a library's function says it failed, both ways.
pub trait Convention<R> {
    /// Whether the function can fail at all.
    const CAN_FAIL: bool = true;
    /// Whether `code` reads back what `fail` wrote: false where a failed answer is also a true
    /// one, such as a count of 0.
    const READS_BACK: bool = true;
    /// Makes the answer that says "failed with `code`", and writes the error word if there is one.
    fn fail(&self, code: NonZeroI32) -> R;
    /// Returns the code `answer` stands for, or `None` for success.
    fn code(&self, answer: &R) -> Option<NonZeroI32>;
}

/// Marks a convention with nothing to hold, so that `.convention(..)` may be left out.
#[diagnostic::on_unimplemented(
    message = "this call's convention holds a value, so the call must be given one",
    label = "write `.convention(..)` before this",
    note = "`{Self}` is not `Stateless`: only a convention with nothing to hold may be left out; its answer is read with that value's own `code(&answer)`"
)]
pub trait Stateless: Default {}

/// The function returns its failure code, and 0 for success.
#[derive(Clone, Copy, Debug, Default)]
pub struct ByCode;
impl Stateless for ByCode {}
impl Convention<c_int> for ByCode {
    #[inline]
    fn fail(&self, code: NonZeroI32) -> c_int {
        code.get()
    }
    #[inline]
    fn code(&self, answer: &c_int) -> Option<NonZeroI32> {
        NonZeroI32::new(*answer)
    }
}
impl Convention<u32> for ByCode {
    #[inline]
    fn fail(&self, code: NonZeroI32) -> u32 {
        code.get().cast_unsigned()
    }
    #[inline]
    fn code(&self, answer: &u32) -> Option<NonZeroI32> {
        NonZeroI32::new(answer.cast_signed())
    }
}

/// The function returns its failure code negated (`-ENOMEM`); 0 or more is success.
#[derive(Clone, Copy, Debug, Default)]
pub struct NegatedErrno;
impl Stateless for NegatedErrno {}
/// The function returns -1, and `errno` says why.
#[derive(Clone, Copy, Debug, Default)]
pub struct MinusOneErrno;
impl Stateless for MinusOneErrno {}
macro_rules! signed {
    ($($t:ty)*) => { $(
        impl Convention<$t> for NegatedErrno {
            #[inline]
            fn fail(&self, code: NonZeroI32) -> $t {
                -(code.get() as $t)
            }
            #[inline]
            fn code(&self, answer: &$t) -> Option<NonZeroI32> {
                // An answer too long for a code is still a failure.
                (*answer < 0).then(|| i32::try_from(answer.wrapping_neg()).ok().and_then(NonZeroI32::new).unwrap_or(NO_CODE))
            }
        }
        impl Convention<$t> for MinusOneErrno {
            #[inline]
            fn fail(&self, code: NonZeroI32) -> $t {
                errno::fail(code);
                -1
            }
            #[inline]
            fn code(&self, answer: &$t) -> Option<NonZeroI32> {
                (*answer == -1).then(errno::failed)
            }
        }
    )* };
}
signed! { i32 i64 isize }

/// The function returns null, and `errno` says why.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullErrno;
impl Stateless for NullErrno {}
impl<T> Convention<*mut T> for NullErrno {
    #[inline]
    fn fail(&self, code: NonZeroI32) -> *mut T {
        errno::fail(code);
        ptr::null_mut()
    }
    #[inline]
    fn code(&self, answer: &*mut T) -> Option<NonZeroI32> {
        answer.is_null().then(errno::failed)
    }
}
impl<T> Convention<*const T> for NullErrno {
    #[inline]
    fn fail(&self, code: NonZeroI32) -> *const T {
        errno::fail(code);
        ptr::null()
    }
    #[inline]
    fn code(&self, answer: &*const T) -> Option<NonZeroI32> {
        answer.is_null().then(errno::failed)
    }
}

/// The function has no way to fail.
#[derive(Clone, Copy, Debug, Default)]
pub struct CannotFail;
impl Stateless for CannotFail {}
impl<R> Convention<R> for CannotFail {
    const CAN_FAIL: bool = false;
    fn fail(&self, _: NonZeroI32) -> R {
        unreachable!("never asked: `CAN_FAIL` is false")
    }
    #[inline]
    fn code(&self, _: &R) -> Option<NonZeroI32> {
        None
    }
}

/// A call a library declares and makes itself.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a library's call",
    note = "one of worldports' own calls is made by its own name, at a site too: `w.at(site).sync_all(..)`"
)]
pub trait LibraryCall: Call {
    /// What it is made on; `()` for nothing.
    type Handle: Handle;
    /// What the function returns.
    type Returned;
    /// How it reports a failure.
    type Fails: Convention<Self::Returned>;
    /// Every failure a test may ask for, by name. With none, the call is told as failed when it
    /// fails, and no test can refuse it.
    const CODES: &'static [Code];
    /// Whether it may wait for something outside the thread.
    const MAY_WAIT: bool;
    /// Whether it creates something, gives one away, hands one over or destroys one.
    const MOVES_OWNERSHIP: bool;
}

/// Reads a library call's answer with the convention its entry declares. Every
/// [`LibraryCall`] has it, and none can replace it.
pub trait LibraryCallExt: LibraryCall {
    /// Returns the code `answer` failed with, or `None` for success: `post_send::failure(&r)`.
    ///
    /// Naming the convention a second time (`ByCode.code(&r)`) lets the two differ, and then a
    /// refused call reads as a success.
    #[inline(always)]
    #[must_use]
    fn failure(answer: &Self::Returned) -> Option<NonZeroI32>
    where
        Self::Fails: Stateless,
    {
        Self::Fails::default().code(answer)
    }
}
impl<C: LibraryCall> LibraryCallExt for C {}

#[doc(hidden)]
pub struct Declared;
#[doc(hidden)]
pub struct Given<F>(F);
/// Where a call's convention comes from: what the entry declares, or `.convention(..)`.
#[doc(hidden)]
pub trait Settled<C: LibraryCall> {
    fn settle(self) -> C::Fails;
}
impl<C: LibraryCall<Fails: Stateless>> Settled<C> for Declared {
    #[inline(always)]
    fn settle(self) -> C::Fails {
        C::Fails::default()
    }
}
impl<C: LibraryCall> Settled<C> for Given<C::Fails> {
    #[inline(always)]
    fn settle(self) -> C::Fails {
        self.0
    }
}

/// A library call not made yet. Only worldports builds one, and only it makes the call.
#[must_use = "the call is not made until `run` or `run_always`"]
pub struct PreparedCall<'a, W: World, C: LibraryCall, F = Declared> {
    world: &'a W,
    site: Option<Site<C>>,
    handle: C::Handle,
    args: Option<fmt::Arguments<'a>>,
    fails: F,
}

impl<'a, W: World, C: LibraryCall> PreparedCall<'a, W, C> {
    #[inline(always)]
    pub(super) fn new(world: &'a W, site: Option<Site<C>>, handle: C::Handle) -> Self {
        Self {
            world,
            site,
            handle,
            args: None,
            fails: Declared,
        }
    }
    /// Gives the convention, for a library whose error word is found only at run time.
    #[inline(always)]
    pub fn convention(self, fails: C::Fails) -> PreparedCall<'a, W, C, Given<C::Fails>> {
        PreparedCall {
            world: self.world,
            site: self.site,
            handle: self.handle,
            args: self.args,
            fails: Given(fails),
        }
    }
}

impl<'a, W: World, C: LibraryCall, F> PreparedCall<'a, W, C, F> {
    /// Gives the other arguments, for a log: written only when an observer asks.
    ///
    /// `format_args!(..)` borrows what it is given, so it is written in the statement that ends in
    /// `run`: kept in a `let` first, it does not compile (E0716).
    #[inline(always)]
    pub fn args(mut self, args: fmt::Arguments<'a>) -> Self {
        self.args = Some(args);
        self
    }
    /// Makes the call with `real`, unless an observer refuses it.
    ///
    /// # Panics
    ///
    /// If an observer answers a verdict the call does not allow ([`TypedCall::allows`]): a code
    /// the entry does not list, or a failure for an entry that lists none. Not on a thread that is
    /// already unwinding: the call is made.
    #[inline(always)]
    #[track_caller]
    pub fn run(self, real: impl FnOnce() -> C::Returned) -> C::Returned
    where
        F: Settled<C>, // here, not on the `impl`: only so is `Stateless`'s message shown
    {
        self.sequence::<false, _>(real)
    }
    /// Makes the call with `real` whatever an observer answers, for a call nobody can handle the
    /// failure of: one in a drop, or one that undoes a half-finished setup.
    ///
    /// # Panics
    ///
    /// After the call, if an observer answered anything but [`Verdict::Run`]: its refusal did not
    /// happen. Not on a thread that is already unwinding.
    #[inline(always)]
    #[track_caller]
    pub fn run_always(self, real: impl FnOnce() -> C::Returned) -> C::Returned
    where
        F: Settled<C>, // here, not on the `impl`: only so is `Stateless`'s message shown
    {
        self.sequence::<true, _>(real)
    }

    #[inline(always)]
    #[track_caller]
    fn sequence<const ALWAYS: bool, M: FnOnce() -> C::Returned>(self, real: M) -> C::Returned
    where
        F: Settled<C>,
    {
        const { check::<C>() }
        let mut real = Make::<_, _, ALWAYS> { real: Some(real) };
        let fails = self.fails.settle();
        let args = self.args;
        let detail = |f: &mut fmt::Formatter<'_>| match args {
            Some(a) => f.write_fmt(a),
            None => Ok(()),
        };
        let call = TypedCall::library::<C>(self.handle.number(), self.site.as_ref().map(Site::name), ALWAYS, &detail);
        let site = self.site.map(|s| {
            self.world.enter_site(s.name(), C::ENTRY);
            Leave(self.world)
        });
        let mut made = || Entered { world: self.world, call: &call }.make(&mut real, &fails);
        let (returned, told) = match self.world.enter_call(&call) {
            Verdict::Run => (Some(made()), None),
            _ if ALWAYS => {
                let r = made();
                drop(site);
                drop(real);
                call.ignored();
                return r;
            }
            verdict if !call.allows(verdict) => {
                rejected(self.world, &call, verdict);
                (Some(made()), None)
            }
            Verdict::Refuse(code) => (None, Some(code)),
            Verdict::RunThenReport(code) => (Some(made()), Some(code)),
        };
        drop(site);
        // What the closure owned, and an answer nobody gets, go first: their drops may write the
        // error word.
        drop(real);
        match (returned, told) {
            (r, Some(code)) => {
                drop(r);
                asking(|| fails.fail(code))
            }
            (Some(r), None) => r,
            (None, None) => unreachable!(),
        }
    }
}

/// A verdict worldports rejects. A wrapper forwards every call it does not refuse, so after a
/// `RunThenReport` the observers inside it are entered: they are told the call was not made.
/// Returns only on a thread that is already unwinding, where a second panic ends the process:
/// the call is then made, as for [`Verdict::Run`].
#[cold]
#[inline(never)]
#[track_caller]
fn rejected<W: World>(world: &W, call: &TypedCall<'_>, verdict: Verdict) {
    if thread::panicking() {
        return;
    }
    if matches!(verdict, Verdict::RunThenReport(_)) {
        world.leave_call(call, CallEnd::not_made());
    }
    call.reject(verdict)
}

/// The call itself. If it must happen and an observer panics first, it is made as the panic
/// passes. `ALWAYS` is a const parameter: a run-time flag would leave a second copy of the closure
/// in the drop of a plain `run`.
struct Make<R, F: FnOnce() -> R, const ALWAYS: bool> {
    real: Option<F>,
}
impl<R, F: FnOnce() -> R, const ALWAYS: bool> Make<R, F, ALWAYS> {
    #[inline(always)]
    fn make(&mut self) -> R {
        match self.real.take() {
            Some(f) => f(),
            None => unreachable!(),
        }
    }
}
impl<R, F: FnOnce() -> R, const ALWAYS: bool> Drop for Make<R, F, ALWAYS> {
    #[inline(always)]
    fn drop(&mut self) {
        if ALWAYS && let Some(f) = self.real.take() {
            f();
        }
    }
}

/// Tells the observer the call ended, also when it unwinds.
struct Entered<'a, 'c, W: World> {
    world: &'a W,
    call: &'a TypedCall<'c>,
}
impl<W: World> Entered<'_, '_, W> {
    #[inline(always)]
    #[track_caller]
    fn make<R, F: FnOnce() -> R, const ALWAYS: bool>(self, real: &mut Make<R, F, ALWAYS>, fails: &impl Convention<R>) -> R {
        let r = real.make();
        let (world, call) = (self.world, self.call);
        mem::forget(self);
        // Worked out when first asked, and kept: the next observer may have changed `errno`.
        let known = Cell::new(None);
        world.leave_call(
            call,
            CallEnd::asked(&|| {
                known.get().unwrap_or_else(|| {
                    let code = asking(|| fails.code(&r));
                    known.set(Some(code));
                    code
                })
            }),
        );
        r
    }
}
impl<W: World> Drop for Entered<'_, '_, W> {
    #[inline(always)]
    fn drop(&mut self) {
        self.world.leave_call(self.call, CallEnd::panicked());
    }
}

impl<'w, W: World, C: Call> At<'w, W, C> {
    /// Starts the site's library call, on `handle`.
    #[inline(always)]
    pub fn call(self, handle: C::Handle) -> PreparedCall<'w, W, C>
    where
        C: LibraryCall, // here, so that a site of another kind of call is told what it is
    {
        let (world, site) = self.parts();
        PreparedCall::new(world, Some(site), handle)
    }
}

/// Every part name, and `trap`: no library may take one.
const PARTS: &[&str] = &[
    "fs",
    "shm",
    "env",
    "os",
    "net",
    "processes",
    "signals",
    "loader",
    "random",
    "threads",
    "clock",
    "endpoint",
    "store",
    "trap",
];

/// Returns whether `name` is the name of a part of the world, which no library's entries may take.
#[must_use]
pub const fn is_part_name(name: &str) -> bool {
    let mut i = 0;
    while i < PARTS.len() {
        if same(PARTS[i], name) {
            return true;
        }
        i += 1;
    }
    false
}

/// Checks a library's entry: its name, and that its facts agree. `library_calls!` runs it at the
/// declaration, and `run` in the program that picks a world.
#[doc(hidden)]
pub const fn check<C: LibraryCall>() {
    if let Some(why) = grammar(C::ENTRY) {
        refuse(C::ENTRY, why)
    }
    let can_fail = <C::Fails as Convention<C::Returned>>::CAN_FAIL;
    if !can_fail && !C::CODES.is_empty() {
        refuse(C::ENTRY, "cannot fail (its convention says so), and lists `CODES`")
    }
    if can_fail && size_of::<C::Returned>() == 0 {
        refuse(C::ENTRY, "returns nothing, so it cannot report a failure: `type Fails = CannotFail`")
    }
    let mut i = 0;
    while i < C::CODES.len() {
        if C::CODES[i].0.is_empty() {
            refuse(C::ENTRY, "lists a failure with no name in `CODES`")
        }
        let mut j = 0;
        while j < i {
            if same(C::CODES[i].0, C::CODES[j].0) {
                refuse(C::ENTRY, "lists one failure twice in `CODES`")
            }
            j += 1;
        }
        i += 1;
    }
}

/// Checks one `library_calls!` block: no entry twice.
#[doc(hidden)]
pub const fn check_table(table: &LibraryCalls) {
    let rows = table.rows();
    let mut i = 0;
    while i < rows.len() {
        let mut j = 0;
        while j < i {
            if same(rows[i].entry(), rows[j].entry()) {
                refuse(rows[i].entry(), "is given twice in one `library_calls!`")
            }
            j += 1;
        }
        i += 1;
    }
}

/// What is wrong with `entry`, if anything: it is `<library>.<name>`.
const fn grammar(entry: &str) -> Option<&'static str> {
    let b = entry.as_bytes();
    let mut dot = 0;
    while dot < b.len() && b[dot] != b'.' {
        if !(b[dot].is_ascii_lowercase() || b[dot] == b'_' || (dot > 0 && b[dot].is_ascii_digit())) {
            return Some("is not `<library>.<name>`: the library is in lower case, with no spaces");
        }
        dot += 1;
    }
    if dot == 0 || dot + 1 >= b.len() {
        return Some("is not `<library>.<name>`");
    }
    let mut i = dot + 1;
    while i < b.len() {
        if b[i] == b'.' {
            return Some("is not `<library>.<name>`: it has one dot");
        }
        if !(b[i].is_ascii_alphabetic() || b[i] == b'_' || (i > dot + 1 && b[i].is_ascii_digit())) {
            return Some("is not `<library>.<name>`: the name is a C name, with no spaces");
        }
        i += 1;
    }
    if is_part_name(entry.split_at(dot).0) {
        return Some("takes the name of a part of the world: pick another library name");
    }
    None
}

/// Stops the build with `entry` and `why` in the message.
#[track_caller]
const fn refuse(entry: &str, why: &str) -> ! {
    const fn put(out: &mut [u8; 256], mut at: usize, s: &str) -> usize {
        let s = s.as_bytes();
        let mut i = 0;
        while i < s.len() && at < out.len() {
            out[at] = s[i];
            at += 1;
            i += 1;
        }
        at
    }
    let mut out = [0; 256];
    let mut n = put(&mut out, 0, "the entry `");
    n = put(&mut out, n, entry);
    n = put(&mut out, n, "` ");
    n = put(&mut out, n, why);
    match str::from_utf8(out.split_at(n).0) {
        Ok(text) => panic!("{}", text),
        Err(_) => panic!("a library's entry is `<library>.<name>`"),
    }
}

#[cfg(test)]
mod tests {
    use core::num::NonZeroI32;

    use super::{Convention, MinusOneErrno, NegatedErrno, NullErrno, grammar, is_part_name};
    use crate::{NO_CODE, errno, set_errno};

    #[test]
    fn an_entry_is_a_library_a_dot_and_a_name() {
        for good in ["ibverbs.post_send", "mlx5dv.wr_rdma", "cuda.cuMemAlloc_v2", "card._start"] {
            assert_eq!(grammar(good), None, "{good}");
        }
        for bad in [
            "",
            ".",
            "post",
            "stub.",
            ".post",
            "Stub.Post",
            "stub post.x y",
            "a.b.c",
            "5g.post",
            "stub.2x",
            "stub.x y",
            "os.sneaky",
            "trap.x",
            "clock.now",
        ] {
            assert!(grammar(bad).is_some(), "{bad}");
        }
        assert!(is_part_name("trap") && is_part_name("store") && !is_part_name("o") && !is_part_name("oss"));
    }

    #[test]
    fn a_failure_with_no_code_reads_back() {
        let null: *mut u8 = NullErrno.fail(NO_CODE);
        assert_eq!((errno(), NullErrno.code(&null)), (0, Some(NO_CODE)));
        let minus: i32 = MinusOneErrno.fail(NO_CODE);
        assert_eq!((minus, MinusOneErrno.code(&minus)), (-1, Some(NO_CODE)));
        let negated: i32 = NegatedErrno.fail(NO_CODE);
        assert_eq!(NegatedErrno.code(&negated), Some(NO_CODE));
        assert_eq!((NegatedErrno.code(&(-(1_i64 << 32))), NegatedErrno.code(&-12_i64)), (Some(NO_CODE), NonZeroI32::new(12)));
        set_errno(0);
    }
}
