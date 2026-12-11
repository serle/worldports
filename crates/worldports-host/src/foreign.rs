//! `foreign_part!`: the impls that let a test's own part sit beside `Host`'s in one world.

/// Writes the impls a part of a test's own needs to sit beside `Host`'s parts in one world.
///
/// Each of its resources, named to `Host`'s parts, is a foreign descriptor (a call with it
/// answers `EBADF`); each of `Host`'s resources, named to the part, is the part's
/// `Descriptor::default()` (none of its own). Its world is written with [`parts!`](crate::parts).
///
/// A world states which resources cross between its parts, so a double of one part answers to
/// the bounds of the others: without this, an in-memory files part beside `Host`'s system calls
/// writes a dozen impls by hand.
///
/// The part and its resources are named as types with no parameters of their own: a generic
/// part (`MemFs<T>`) writes the impls by hand, or names one instance (`MemFs<Quotes>`).
///
/// ```
/// # use std::{io, path::Path};
/// # use worldports::{DirEntry, Fs, Leak, Metadata, OpenOptions, Reach};
/// use worldports::{AsDescriptor, Descriptors, LibraryFd};
/// use worldports_host::{foreign_part, parts};
///
/// /// Files that are never found.
/// #[derive(Clone, Debug)]
/// struct NoFiles;
/// /// A file of `NoFiles`, never opened.
/// #[derive(Debug)]
/// struct Never;
///
/// impl Descriptors for NoFiles {
///     type Descriptor<'a> = Option<u32>; // `None`: not one of its own
///     fn library_descriptor(_: &LibraryFd<'_>) -> Option<u32> {
///         None
///     }
/// }
/// impl AsDescriptor<NoFiles> for Never {
///     fn as_descriptor(&self) -> Option<u32> {
///         Some(0)
///     }
/// }
/// # impl Leak for Never {}
/// # impl io::Read for Never { fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Ok(0) } }
/// # impl io::Write for Never { fn write(&mut self, b: &[u8]) -> io::Result<usize> { Ok(b.len()) } fn flush(&mut self) -> io::Result<()> { Ok(()) } }
/// # impl io::Seek for Never { fn seek(&mut self, _: io::SeekFrom) -> io::Result<u64> { Ok(0) } }
/// # impl Fs for NoFiles {
/// #     type File = Never;
/// #     type Dir = Never;
/// #     // SAFETY: it finds no file, so no call reaches a device.
/// #     fn reach(&self) -> Reach { unsafe { Reach::simulated_by::<Self>() } }
/// #     fn read(&self, _: impl AsRef<Path>) -> io::Result<Vec<u8>> { Err(io::ErrorKind::NotFound.into()) }
/// #     fn metadata(&self, _: impl AsRef<Path>) -> io::Result<Metadata> { Err(io::ErrorKind::NotFound.into()) }
/// #     fn open(&self, _: impl AsRef<Path>, _: &OpenOptions) -> io::Result<Never> { Err(io::ErrorKind::NotFound.into()) }
/// # }
///
/// foreign_part! { part: NoFiles, resources: [Never] }
///
/// let w = parts! { fs: NoFiles };
/// # let _ = w;
/// ```
#[macro_export]
macro_rules! foreign_part {
    (part: $part:ty, resources: [$($resource:ty),* $(,)?] $(,)?) => {
        $(
            impl<C: $crate::__worldports::Clock, K: $crate::Kernel> $crate::__worldports::AsDescriptor<$crate::LibcOs<C, K>> for $resource {
                #[inline]
                fn as_descriptor(&self) -> $crate::HostDescriptor<'_> {
                    $crate::HostDescriptor::FOREIGN
                }
            }
            impl<K: $crate::Kernel> $crate::__worldports::AsDescriptor<$crate::StdFs<K>> for $resource {
                #[inline]
                fn as_descriptor(&self) -> $crate::HostDescriptor<'_> {
                    $crate::HostDescriptor::FOREIGN
                }
            }
            impl<C: $crate::__worldports::Clock, K: $crate::Kernel> $crate::__worldports::AsDescriptor<$crate::LibcNet<C, K>> for $resource {
                #[inline]
                fn as_descriptor(&self) -> $crate::HostDescriptor<'_> {
                    $crate::HostDescriptor::FOREIGN
                }
            }
            impl<C: $crate::__worldports::Clock, K: $crate::Kernel, E: $crate::__worldports::Env + 'static> $crate::__worldports::AsDescriptor<$crate::LibcProcesses<C, K, E>> for $resource {
                #[inline]
                fn as_descriptor(&self) -> $crate::HostDescriptor<'_> {
                    $crate::HostDescriptor::FOREIGN
                }
            }
            impl<C: $crate::__worldports::Clock, K: $crate::Kernel> $crate::__worldports::AsDescriptor<$crate::LibcSignals<C, K>> for $resource {
                #[inline]
                fn as_descriptor(&self) -> $crate::HostDescriptor<'_> {
                    $crate::HostDescriptor::FOREIGN
                }
            }
            impl<K: $crate::Kernel> $crate::__worldports::AsDescriptor<$crate::PosixShm<K>> for $resource {
                #[inline]
                fn as_descriptor(&self) -> $crate::HostDescriptor<'_> {
                    $crate::HostDescriptor::FOREIGN
                }
            }
        )*
        $crate::foreign_part!(@host $part; [] ::std::fs::File);
        $crate::foreign_part!(@host $part; [] $crate::StdDir);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcFd<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcTcpStream<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcTcpListener<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcUdpSocket<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcUnixStream<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcUnixStreamListener<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcUnixSeqpacket<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcUnixSeqpacketListener<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcReceivedFd<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcReceivedSocket<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::PosixRegion<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcChild<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcPipeReader<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcPipeWriter<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcPidfd<K>);
        $crate::foreign_part!(@host $part; [K: $crate::Kernel] $crate::LibcSubscription<K>);
    };
    (@host $part:ty; [$($g:tt)*] $resource:ty) => {
        impl<$($g)*> $crate::__worldports::AsDescriptor<$part> for $resource {
            #[inline]
            fn as_descriptor(&self) -> <$part as $crate::__worldports::Descriptors>::Descriptor<'_> {
                ::core::default::Default::default()
            }
        }
    };
}
