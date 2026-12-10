//! Descriptors without a kernel: how a part names an open resource in a call.
//!
//! Design: .notes/design/WORLDPORTS.md §01b

/// A part that names open resources in its calls, and what it reads from one.
///
/// A part that runs on a kernel reads a borrowed descriptor; an in-memory part reads an index
/// or a handle of its own. Nothing in the contract says which.
pub trait Descriptors {
    /// What this part reads from a resource named in a call.
    type Descriptor<'a>
    where
        Self: 'a;
}

/// A resource part `P` can name in a call: one of its own, or one of a sibling part's.
///
/// A world states once which of its parts' resources cross to which part (a file to the system
/// calls, a memfd to the files), so code generic over a world needs no bound of its own.
///
/// ```
/// use worldports::{AsDescriptor, Descriptors};
///
/// /// A part whose resources are numbered entries of its own table.
/// struct Table;
/// impl Descriptors for Table {
///     type Descriptor<'a> = usize;
/// }
///
/// /// An open entry of that table.
/// struct Entry(usize);
/// impl AsDescriptor<Table> for Entry {
///     fn as_descriptor(&self) -> usize {
///         self.0
///     }
/// }
///
/// assert_eq!(Entry(3).as_descriptor(), 3);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a resource `{P}` can name: it does not implement `AsDescriptor<{P}>`",
    label = "a part names only its own resources and those its world says cross to it",
    note = "a world states which resources cross between its parts in the bounds of its `World` impl"
)]
pub trait AsDescriptor<P: Descriptors + ?Sized> {
    /// Returns what `P` reads from this resource.
    fn as_descriptor(&self) -> P::Descriptor<'_>;
}

impl<P: Descriptors + ?Sized, R: AsDescriptor<P> + ?Sized> AsDescriptor<P> for &R {
    #[inline]
    fn as_descriptor(&self) -> P::Descriptor<'_> {
        (**self).as_descriptor()
    }
}
