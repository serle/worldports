//! The NVMe passthrough values: [`NvmeNamespace`], read from a namespace's character device and
//! never forged; [`NvmeCmd`], a raw command's words; [`NvmeCompletion`], the device's answer; and
//! the Identify read at open, [`Cns`] and [`IdentifyPage`].

use core::fmt;

/// One NVMe namespace as its device reports it: its device number, id, block size and metadata.
///
/// Opaque: made by `Os::nvme_namespace` from the device, or by a world's own implementation
/// through the `unsafe` [`NvmeNamespace::from_parts`].
///
/// A ring's typed NVMe operations derive the transfer's block count from it, so a value that lied
/// about its block size would make the device write past a slot; that is why it has no safe
/// constructor.
///
/// ```compile_fail,E0451
/// let forged = worldports::NvmeNamespace { rdev: 0, nsid: 1, lba_size: 512, metadata_size: 0, extended_lba: false };
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct NvmeNamespace {
    rdev: u64,
    nsid: u32,
    lba_size: u32,
    metadata_size: u16,
    extended_lba: bool,
}

impl fmt::Debug for NvmeNamespace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvmeNamespace")
            .field("rdev", &format_args!("{:#x}", self.rdev))
            .field("nsid", &self.nsid)
            .field("lba_size", &self.lba_size)
            .field("metadata_size", &self.metadata_size)
            .field("extended_lba", &self.extended_lba)
            .finish()
    }
}

impl NvmeNamespace {
    /// Returns a namespace of these values: what a world's own `nvme_namespace` answers.
    ///
    /// ```
    /// use worldports::NvmeNamespace;
    ///
    /// // SAFETY: the values are the simulated device's own.
    /// let ns = unsafe { NvmeNamespace::from_parts(0xee01, 1, 4096, 0, false) };
    /// assert_eq!((ns.nsid(), ns.lba_size()), (1, 4096));
    /// ```
    ///
    /// # Safety
    ///
    /// The values are the device's own, read from the device `rdev` names, as
    /// `Os::nvme_namespace` reads them.
    #[expect(unsafe_code, reason = "a promise the compiler cannot check: the `# Safety` section states it")]
    #[must_use]
    pub const unsafe fn from_parts(rdev: u64, nsid: u32, lba_size: u32, metadata_size: u16, extended_lba: bool) -> Self {
        Self {
            rdev,
            nsid,
            lba_size,
            metadata_size,
            extended_lba,
        }
    }

    /// Returns the namespace's character device's number (`st_rdev`).
    #[inline]
    #[must_use]
    pub const fn rdev(&self) -> u64 {
        self.rdev
    }

    /// Returns the namespace id.
    #[inline]
    #[must_use]
    pub const fn nsid(&self) -> u32 {
        self.nsid
    }

    /// Returns the bytes in one logical block.
    #[inline]
    #[must_use]
    pub const fn lba_size(&self) -> u32 {
        self.lba_size
    }

    /// Returns the metadata bytes per block: 0 for a format without metadata.
    #[inline]
    #[must_use]
    pub const fn metadata_size(&self) -> u16 {
        self.metadata_size
    }

    /// Returns whether the metadata is interleaved with each block (an extended LBA).
    #[inline]
    #[must_use]
    pub const fn extended_lba(&self) -> bool {
        self.extended_lba
    }
}

/// One NVMe command for `RingOp::nvme_raw`: the opcode and the command words a program sets. The
/// ring fills the namespace id, the data address and length from the slot, and zero metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NvmeCmd {
    /// The opcode, of the NVM command set.
    pub opcode: u8,
    /// Command dword 2.
    pub cdw2: u32,
    /// Command dword 3.
    pub cdw3: u32,
    /// Command dword 10.
    pub cdw10: u32,
    /// Command dword 11.
    pub cdw11: u32,
    /// Command dword 12.
    pub cdw12: u32,
    /// Command dword 13.
    pub cdw13: u32,
    /// Command dword 14.
    pub cdw14: u32,
    /// Command dword 15.
    pub cdw15: u32,
    /// The kernel's timeout for the command, in milliseconds; 0 is the driver's default.
    pub timeout_ms: u32,
}

/// An NVMe command's answer: the status field and the command-specific result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NvmeCompletion {
    /// The status field: 0 for success.
    pub status: u16,
    /// The result dwords.
    pub result: u64,
}

/// Which Identify page `Os::nvme_identify` reads (its `CNS` value).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cns {
    /// The namespace's own page (`CNS` 0), for the namespace the device node names.
    Namespace,
    /// The controller's page (`CNS` 1).
    Controller,
    /// The active namespace ids (`CNS` 2).
    ActiveNamespaces,
}

impl Cns {
    /// Returns the command's `CNS` value.
    #[inline]
    #[must_use]
    pub const fn to_raw(self) -> u8 {
        match self {
            Self::Namespace => 0,
            Self::Controller => 1,
            Self::ActiveNamespaces => 2,
        }
    }
}

/// One 4,096-byte Identify page, as the device answered it.
#[derive(Clone, PartialEq, Eq)]
pub struct IdentifyPage(Box<[u8; IdentifyPage::LEN]>);

impl fmt::Debug for IdentifyPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IdentifyPage({} bytes)", Self::LEN)
    }
}

impl IdentifyPage {
    /// The page's length.
    pub const LEN: usize = 4096;

    /// Returns the page of `bytes`: what a world's own `nvme_identify` answers.
    #[must_use]
    pub fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(Box::new(bytes))
    }

    /// Returns the page's bytes.
    #[inline]
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }
}
