//! The processor's features, as `Os::cpu_features` answers them: [`CpuFeatures`], a set of
//! [`CpuFeature`]s of one [`Arch`], named as std's detection names them.

use core::fmt;

use std::string::String;

use thiserror::Error;

/// A processor architecture worldports runs on, or declares for a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Arch {
    /// x86-64.
    X86_64,
    /// AArch64 (64-bit Arm).
    Aarch64,
}

/// A feature name the architecture's detection does not know: the architecture and the text.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("no {arch:?} feature is named `{name}`")]
pub struct UnknownFeature {
    /// The architecture the name was read for.
    pub arch: Arch,
    /// The name given.
    pub name: String,
}

/// A feature of another architecture than the machine's, given to
/// [`CpuFeatures::from_features`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{feature:?} is not a feature of an {machine:?} machine")]
pub struct ForeignFeature {
    /// The feature given.
    pub feature: CpuFeature,
    /// The machine's architecture.
    pub machine: Arch,
}

/// Writes [`CpuFeature`] from one table: each variant, std's name for it, and where the machine
/// reports it: on x86-64 a CPUID bit, on AArch64 the `AT_HWCAP` and `AT_HWCAP2` bits it needs.
macro_rules! cpu_features {
    (
        x86_64 { $($x:ident = $xname:literal at $leaf:literal, $sub:literal, $reg:ident, $bit:literal;)* }
        aarch64 { $($a:ident = $aname:literal at [$($h:literal),*] [$($h2:literal),*];)* }
    ) => {
        /// A processor feature of any architecture, named as std's detection names it: one enum
        /// on every target, so a test on one machine can declare another's features.
        ///
        /// [`CpuFeature::name`] is std's name, and [`CpuFeature::parse`] reads it for an
        /// architecture: `aes` and `sm4` name a feature on both, as `X86Aes` and `Aarch64Aes`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum CpuFeature {
            $(
                #[doc = concat!("`", $xname, "` (x86-64): CPUID leaf `", stringify!($leaf), "`, subleaf ", stringify!($sub), ", `", stringify!($reg), "` bit ", stringify!($bit), ".")]
                $x,
            )*
            $(
                #[doc = concat!("`", $aname, "` (AArch64): `AT_HWCAP` bits `", stringify!([$($h),*]), "`, `AT_HWCAP2` bits `", stringify!([$($h2),*]), "`.")]
                $a,
            )*
        }

        impl CpuFeature {
            /// Every feature, x86-64's then AArch64's, in std's order.
            pub const ALL: &[Self] = &[$(Self::$x,)* $(Self::$a,)*];

            /// Returns the feature's architecture.
            #[must_use]
            pub const fn arch(self) -> Arch {
                match self {
                    $(Self::$x)|* => Arch::X86_64,
                    $(Self::$a)|* => Arch::Aarch64,
                }
            }

            /// Returns std's name for the feature: `"sse4.2"`, `"aes"`.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$x => $xname,)*
                    $(Self::$a => $aname,)*
                }
            }

            /// Returns the feature `arch`'s detection calls `name`.
            ///
            /// # Errors
            ///
            /// [`UnknownFeature`] when `arch` has no feature of that name.
            pub fn parse(arch: Arch, name: &str) -> Result<Self, UnknownFeature> {
                match (arch, name) {
                    $((Arch::X86_64, $xname) => Ok(Self::$x),)*
                    $((Arch::Aarch64, $aname) => Ok(Self::$a),)*
                    _ => Err(UnknownFeature { arch, name: name.into() }),
                }
            }

            /// Returns where CPUID reports an x86-64 feature: the leaf, the subleaf, the register
            /// (0 to 3 for `eax`, `ebx`, `ecx`, `edx`) and the bit.
            const fn cpuid_bit(self) -> Option<(u32, u32, usize, u32)> {
                match self {
                    $(Self::$x => Some(($leaf, $sub, Reg::$reg as usize, $bit)),)*
                    $(Self::$a)|* => None,
                }
            }

            /// Returns the `AT_HWCAP` and `AT_HWCAP2` bits an AArch64 feature needs, every one of
            /// them: `None` for an x86-64 feature, `[0, 0]` for one std never reports on Linux.
            const fn hwcap_bits(self) -> Option<[u64; 2]> {
                match self {
                    $(Self::$x)|* => None,
                    $(Self::$a => Some([0 $(| 1 << $h)*, 0 $(| 1 << $h2)*]),)*
                }
            }
        }
    };
}

/// A CPUID register, by its index in a leaf's `[eax, ebx, ecx, edx]`.
#[derive(Clone, Copy)]
enum Reg {
    Eax = 0,
    Ebx = 1,
    Ecx = 2,
    Edx = 3,
}

include!("cpu_table.rs");

impl fmt::Display for CpuFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The words a [`CpuFeatures`] holds: one bit per [`CpuFeature`].
const WORDS: usize = CpuFeature::ALL.len().div_ceil(64);

/// The processor's features a program may use: those the processor has and the kernel enabled,
/// on a machine of one architecture.
///
/// A value: `has` answers from the set. A world over the real machine reads it once; a simulator
/// builds it from the machine its scenario declares.
///
/// ```
/// use worldports::{Arch, CpuFeature, CpuFeatures, ForeignFeature};
///
/// let declared = CpuFeatures::from_features(Arch::X86_64, &[CpuFeature::Avx2, CpuFeature::Avx512f])?;
/// assert!(declared.has(CpuFeature::Avx2) && !declared.has(CpuFeature::Sha));
/// assert_eq!(declared.leaf(7, 0), [0, 1 << 5 | 1 << 16, 0, 0]);
/// assert_eq!(CpuFeature::parse(Arch::X86_64, "sse4.2"), Ok(CpuFeature::Sse42));
/// assert_eq!(CpuFeature::parse(Arch::Aarch64, "aes"), Ok(CpuFeature::Aarch64Aes));
/// assert!(CpuFeature::parse(Arch::X86_64, "avx-512f").is_err());
/// let foreign = CpuFeatures::from_features(Arch::Aarch64, &[CpuFeature::Avx2]).unwrap_err();
/// assert_eq!(foreign, ForeignFeature { feature: CpuFeature::Avx2, machine: Arch::Aarch64 });
/// # Ok::<(), ForeignFeature>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CpuFeatures {
    arch: Arch,
    bits: [u64; WORDS],
}

impl CpuFeatures {
    /// Returns the set of no features, on a machine of `arch`.
    #[must_use]
    pub const fn empty(arch: Arch) -> Self {
        Self { arch, bits: [0; WORDS] }
    }

    /// Returns the set holding exactly `features`, on a machine of `arch`.
    ///
    /// # Errors
    ///
    /// [`ForeignFeature`] for the first feature of another architecture.
    pub fn from_features(arch: Arch, features: &[CpuFeature]) -> Result<Self, ForeignFeature> {
        let mut set = Self::empty(arch);
        for &feature in features {
            if feature.arch() != arch {
                return Err(ForeignFeature { feature, machine: arch });
            }
            set.bits[feature as usize / 64] |= 1 << (feature as usize % 64);
        }
        Ok(set)
    }

    /// Returns the machine's architecture.
    #[must_use]
    pub const fn arch(&self) -> Arch {
        self.arch
    }

    /// Returns whether the set holds `feature`: `false` for another architecture's.
    #[must_use]
    pub const fn has(&self, feature: CpuFeature) -> bool {
        self.bits[feature as usize / 64] & (1 << (feature as usize % 64)) != 0
    }

    /// Returns the features held, in [`CpuFeature::ALL`]'s order.
    pub fn iter(&self) -> impl Iterator<Item = CpuFeature> {
        let set = *self;
        CpuFeature::ALL.iter().copied().filter(move |f| set.has(*f))
    }

    /// Returns the CPUID leaf `eax`, subleaf `ecx`, as `[eax, ebx, ecx, edx]` with the bit of each
    /// x86-64 feature held set, and every bit no held feature names clear: all zero on another
    /// architecture. `avx10.2` is the version field of leaf `0x24`, which it sets to 2.
    #[must_use]
    pub fn leaf(&self, eax: u32, ecx: u32) -> [u32; 4] {
        let mut words = [0; 4];
        for (leaf, sub, reg, bit) in self.iter().filter_map(CpuFeature::cpuid_bit) {
            if (leaf, sub) == (eax, ecx) {
                words[reg] |= 1 << bit;
            }
        }
        words
    }
}

impl CpuFeatures {
    /// Returns the `AT_HWCAP` and `AT_HWCAP2` words of the AArch64 features held: every bit a
    /// held feature needs set, every other clear; `[0, 0]` on another architecture. What a
    /// simulator answers for `getauxval(AT_HWCAP)` and `getauxval(AT_HWCAP2)`.
    #[must_use]
    pub fn hwcap(&self) -> [u64; 2] {
        self.iter().filter_map(CpuFeature::hwcap_bits).fold([0; 2], |[a, b], [h, h2]| [a | h, b | h2])
    }

    /// Returns the AArch64 features the kernel's `AT_HWCAP` and `AT_HWCAP2` words report, as
    /// std's detection on Linux reads them: a feature is held when every bit it needs is set,
    /// and Advanced SIMD (and every feature built on it) only when half-precision floating point,
    /// if present, has its SIMD form too.
    #[must_use]
    pub fn from_hwcap(hwcap: [u64; 2]) -> Self {
        let [mut h, h2] = hwcap;
        // std's rule: `fphp` without `asimdhp` disables Advanced SIMD.
        if h & 1 << HWCAP_FPHP != 0 && h & 1 << HWCAP_ASIMDHP == 0 {
            h &= !(1 << HWCAP_ASIMD);
        }
        let mut set = Self::empty(Arch::Aarch64);
        for &feature in CpuFeature::ALL {
            if let Some(bits @ [need, need2]) = feature.hwcap_bits()
                && bits != [0, 0]
                && h & need == need
                && h2 & need2 == need2
            {
                set.bits[feature as usize / 64] |= 1 << (feature as usize % 64);
            }
        }
        set
    }
}

/// `AT_HWCAP`'s Advanced SIMD bit.
const HWCAP_ASIMD: u32 = 1;
/// `AT_HWCAP`'s half-precision floating-point bit.
const HWCAP_FPHP: u32 = 9;
/// `AT_HWCAP`'s half-precision Advanced SIMD bit.
const HWCAP_ASIMDHP: u32 = 10;

impl fmt::Debug for CpuFeatures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuFeatures")
            .field("arch", &self.arch)
            .field("features", &fmt::from_fn(|f| f.debug_set().entries(self.iter().map(CpuFeature::name)).finish()))
            .finish()
    }
}

const _: () = assert!(size_of::<CpuFeature>() == 1, "a feature is one byte");

#[cfg(test)]
mod tests {
    use super::{Arch, CpuFeature, CpuFeatures};

    #[test]
    fn every_feature_parses_back_from_its_name_and_architecture() {
        for &f in CpuFeature::ALL {
            assert_eq!(CpuFeature::parse(f.arch(), f.name()), Ok(f));
        }
        let x86 = CpuFeature::ALL.iter().filter(|f| f.arch() == Arch::X86_64).count();
        assert_eq!((x86, CpuFeature::ALL.len() - x86), (76, 73));
    }

    #[test]
    fn the_shared_names_carry_their_architecture() {
        assert_eq!(CpuFeature::parse(Arch::X86_64, "sm4"), Ok(CpuFeature::X86Sm4));
        assert_eq!(CpuFeature::parse(Arch::Aarch64, "sm4"), Ok(CpuFeature::Aarch64Sm4));
        assert_eq!(CpuFeature::parse(Arch::X86_64, "sve2").map_err(|e| e.to_string()), Err("no X86_64 feature is named `sve2`".into()));
    }

    #[test]
    fn the_hwcap_words_read_back_as_the_features_held() {
        let declared = CpuFeatures::from_features(Arch::Aarch64, &[CpuFeature::Sve2, CpuFeature::Lse, CpuFeature::Aarch64Aes]).expect("AArch64's");
        let [h, h2] = declared.hwcap();
        assert_eq!((h, h2), (1 << 0 | 1 << 1 | 1 << 3 | 1 << 8 | 1 << 22, 1 << 1));
        let read = CpuFeatures::from_hwcap([h, h2]);
        assert!(declared.iter().all(|f| read.has(f)), "{read:?}");
        // What the bits imply as well: Advanced SIMD, FP, SVE.
        assert!(read.has(CpuFeature::Neon) && read.has(CpuFeature::Fp) && read.has(CpuFeature::Sve));
        assert!(!read.has(CpuFeature::Sve2Aes) && !read.has(CpuFeature::PauthLr));
        assert_eq!(CpuFeatures::from_features(Arch::X86_64, &[CpuFeature::Avx2]).expect("x86-64's").hwcap(), [0, 0]);
    }

    #[test]
    fn half_precision_without_its_simd_form_disables_advanced_simd() {
        let fp_fphp_asimd = 1 << 0 | 1 << 9 | 1 << 1;
        let read = CpuFeatures::from_hwcap([fp_fphp_asimd, 0]);
        assert!(read.has(CpuFeature::Fp16) && !read.has(CpuFeature::Neon));
        assert!(CpuFeatures::from_hwcap([fp_fphp_asimd | 1 << 10, 0]).has(CpuFeature::Neon));
    }

    #[test]
    fn every_feature_std_reports_round_trips_through_its_own_bits() {
        for &f in CpuFeature::ALL.iter().filter(|f| f.arch() == Arch::Aarch64) {
            let alone = CpuFeatures::from_features(Arch::Aarch64, &[f]).expect("AArch64's");
            let reported = !matches!(f, CpuFeature::PauthLr | CpuFeature::Tme);
            assert_eq!(CpuFeatures::from_hwcap(alone.hwcap()).has(f), reported, "{f}");
        }
    }

    #[test]
    fn a_set_holds_only_its_own_architecture() {
        let a = CpuFeatures::from_features(Arch::Aarch64, &[CpuFeature::Neon, CpuFeature::Sve2]).expect("AArch64's");
        assert!(a.has(CpuFeature::Sve2) && !a.has(CpuFeature::Avx2));
        assert_eq!(a.leaf(7, 0), [0; 4]);
        assert_eq!(CpuFeatures::empty(Arch::X86_64).iter().count(), 0);
    }
}
