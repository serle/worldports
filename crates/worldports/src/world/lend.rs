//! [`Lend`]: a source whose items borrow it.

/// A source that lends its next item: the item borrows the source until it is dropped, so it can
/// be a view of the source's own memory, and no item is asked for while one is held.
///
/// An `Iterator`'s items outlive the borrow, so one over a ring would have to copy each
/// completion's bytes out. A source is polled, and never waits.
///
/// Anything a call lends can be a source. This one is a ring's completions
/// ([`Os::ring_next`](crate::Os::ring_next)):
///
/// ```
/// use std::io;
///
/// use worldports::{Completion, Lend, Os, RingIssuer, RingOf, World};
///
/// /// The completions posted on a ring, each lent from it.
/// struct Posted<'s, W: World, I: RingIssuer> {
///     world: &'s W,
///     ring: &'s mut RingOf<W, I>,
/// }
///
/// impl<W: World, I: RingIssuer> Lend for Posted<'_, W, I> {
///     type Item<'a>
///         = io::Result<<W::Os as Os>::Completion<'a, I>>
///     where
///         Self: 'a;
///     fn take(&mut self) -> Option<Self::Item<'_>> {
///         self.world.os().ring_next(self.ring).transpose()
///     }
/// }
///
/// /// The bytes moved by everything posted, read where the kernel put them.
/// fn moved<W: World, I: RingIssuer>(mut posted: Posted<'_, W, I>) -> io::Result<usize> {
///     let mut total = 0;
///     while let Some(completion) = posted.take() {
///         total += completion?.result()?;
///     }
///     Ok(total)
/// }
/// ```
///
/// Holding one item while asking for the next does not compile:
///
/// ```compile_fail,E0499
/// use worldports::Lend;
///
/// fn two<S: Lend>(source: &mut S) {
///     let first = source.take();
///     let second = source.take(); // the first is still held
///     drop((first, second));
/// }
/// ```
pub trait Lend {
    /// What is lent, for as long as the source is borrowed.
    type Item<'a>
    where
        Self: 'a;

    /// Lends the next item; `None` when there is nothing yet.
    fn take(&mut self) -> Option<Self::Item<'_>>;
}
