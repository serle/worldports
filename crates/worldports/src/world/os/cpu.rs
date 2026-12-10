//! The processor's features, as `Os::cpu_features` answers them: [`CpuFeatures`], a set of
//! [`CpuFeature`]s named as std's detection macro names them.

use core::{fmt, str::FromStr};

use std::string::String;

use thiserror::Error;

/// A feature name std's detection does not know: the text given.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("`{0}` is not a processor feature std's detection names")]
pub struct UnknownCpuFeature(pub String);

/// Writes [`CpuFeature`] from one table: each variant, std's name for it, and where the
/// processor reports it.
macro_rules! cpu_features {
    ($($variant:ident = $name:literal at $leaf:literal, $sub:literal, $reg:ident, $bit:literal;)*) => {
        /// A processor feature, named as std's `is_x86_feature_detected!` names it.
        ///
        /// [`CpuFeature::name`] is std's name, and `FromStr` parses it:
        /// `"avx512f".parse::<CpuFeature>()` is `Ok(CpuFeature::Avx512f)`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum CpuFeature {
            $(
                #[doc = concat!("`", $name, "`: CPUID leaf `", stringify!($leaf), "`, subleaf ", stringify!($sub), ", `", stringify!($reg), "` bit ", stringify!($bit), ".")]
                $variant,
            )*
        }

        impl CpuFeature {
            /// Every feature, in the table's order.
            pub const ALL: &[Self] = &[$(Self::$variant),*];

            /// Returns std's name for the feature: `"sse4.2"`.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            /// Returns where CPUID reports it: the leaf, the subleaf, the register (0 to 3 for
            /// `eax`, `ebx`, `ecx`, `edx`) and the bit.
            #[must_use]
            pub const fn cpuid_bit(self) -> (u32, u32, usize, u32) {
                match self {
                    $(Self::$variant => ($leaf, $sub, Reg::$reg as usize, $bit),)*
                }
            }
        }

        impl FromStr for CpuFeature {
            type Err = UnknownCpuFeature;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($name => Ok(Self::$variant),)*
                    _ => Err(UnknownCpuFeature(s.into())),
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

cpu_features! {
    Aes = "aes" at 1, 0, Ecx, 25;
    Pclmulqdq = "pclmulqdq" at 1, 0, Ecx, 1;
    Rdrand = "rdrand" at 1, 0, Ecx, 30;
    Rdseed = "rdseed" at 7, 0, Ebx, 18;
    Tsc = "tsc" at 1, 0, Edx, 4;
    Mmx = "mmx" at 1, 0, Edx, 23;
    Sse = "sse" at 1, 0, Edx, 25;
    Sse2 = "sse2" at 1, 0, Edx, 26;
    Sse3 = "sse3" at 1, 0, Ecx, 0;
    Ssse3 = "ssse3" at 1, 0, Ecx, 9;
    Sse4_1 = "sse4.1" at 1, 0, Ecx, 19;
    Sse4_2 = "sse4.2" at 1, 0, Ecx, 20;
    Sse4a = "sse4a" at 0x8000_0001, 0, Ecx, 6;
    Sha = "sha" at 7, 0, Ebx, 29;
    Avx = "avx" at 1, 0, Ecx, 28;
    Avx2 = "avx2" at 7, 0, Ebx, 5;
    Sha512 = "sha512" at 7, 1, Eax, 0;
    Sm3 = "sm3" at 7, 1, Eax, 1;
    Sm4 = "sm4" at 7, 1, Eax, 2;
    Avx512f = "avx512f" at 7, 0, Ebx, 16;
    Avx512cd = "avx512cd" at 7, 0, Ebx, 28;
    Avx512er = "avx512er" at 7, 0, Ebx, 27;
    Avx512pf = "avx512pf" at 7, 0, Ebx, 26;
    Avx512bw = "avx512bw" at 7, 0, Ebx, 30;
    Avx512dq = "avx512dq" at 7, 0, Ebx, 17;
    Avx512vl = "avx512vl" at 7, 0, Ebx, 31;
    Avx512ifma = "avx512ifma" at 7, 0, Ebx, 21;
    Avx512vbmi = "avx512vbmi" at 7, 0, Ecx, 1;
    Avx512vpopcntdq = "avx512vpopcntdq" at 7, 0, Ecx, 14;
    Avx512vbmi2 = "avx512vbmi2" at 7, 0, Ecx, 6;
    Gfni = "gfni" at 7, 0, Ecx, 8;
    Vaes = "vaes" at 7, 0, Ecx, 9;
    Vpclmulqdq = "vpclmulqdq" at 7, 0, Ecx, 10;
    Avx512vnni = "avx512vnni" at 7, 0, Ecx, 11;
    Avx512bitalg = "avx512bitalg" at 7, 0, Ecx, 12;
    Avx512bf16 = "avx512bf16" at 7, 1, Eax, 5;
    Avx512vp2intersect = "avx512vp2intersect" at 7, 0, Edx, 8;
    Avx512fp16 = "avx512fp16" at 7, 0, Edx, 23;
    Avxifma = "avxifma" at 7, 1, Eax, 23;
    Avxneconvert = "avxneconvert" at 7, 1, Edx, 5;
    Avxvnni = "avxvnni" at 7, 1, Eax, 4;
    Avxvnniint16 = "avxvnniint16" at 7, 1, Edx, 10;
    Avxvnniint8 = "avxvnniint8" at 7, 1, Edx, 4;
    F16c = "f16c" at 1, 0, Ecx, 29;
    Fma = "fma" at 1, 0, Ecx, 12;
    Bmi1 = "bmi1" at 7, 0, Ebx, 3;
    Bmi2 = "bmi2" at 7, 0, Ebx, 8;
    Lzcnt = "lzcnt" at 0x8000_0001, 0, Ecx, 5;
    Tbm = "tbm" at 0x8000_0001, 0, Ecx, 21;
    Popcnt = "popcnt" at 1, 0, Ecx, 23;
    Fxsr = "fxsr" at 1, 0, Edx, 24;
    Xsave = "xsave" at 1, 0, Ecx, 26;
    Xsaveopt = "xsaveopt" at 0xd, 1, Eax, 0;
    Xsaves = "xsaves" at 0xd, 1, Eax, 3;
    Xsavec = "xsavec" at 0xd, 1, Eax, 1;
    Cmpxchg16b = "cmpxchg16b" at 1, 0, Ecx, 13;
    Kl = "kl" at 7, 0, Ecx, 23;
    Widekl = "widekl" at 0x19, 0, Ebx, 2;
    Adx = "adx" at 7, 0, Ebx, 19;
    Rtm = "rtm" at 7, 0, Ebx, 11;
    Movbe = "movbe" at 1, 0, Ecx, 22;
    Ermsb = "ermsb" at 7, 0, Ebx, 9;
}

impl fmt::Display for CpuFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The processor's features a program may use: those the processor has and the kernel enabled.
///
/// A value: `has` answers from the set. A world over the real machine reads it once; a simulator
/// builds it from the features its scenario declares.
///
/// ```
/// use worldports::{CpuFeature, CpuFeatures};
///
/// let declared = CpuFeatures::from_features(&[CpuFeature::Avx2, CpuFeature::Avx512f]);
/// assert!(declared.has(CpuFeature::Avx2) && !declared.has(CpuFeature::Sha));
/// assert_eq!(declared.leaf(7, 0), [0, 1 << 5 | 1 << 16, 0, 0]);
/// assert_eq!("sse4.2".parse::<CpuFeature>(), Ok(CpuFeature::Sse4_2));
/// assert!("avx-512f".parse::<CpuFeature>().is_err());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CpuFeatures(u64);

impl CpuFeatures {
    /// The empty set: a world that declares no features.
    pub const NONE: Self = Self(0);

    /// Returns the set holding exactly `features`.
    #[must_use]
    pub fn from_features(features: &[CpuFeature]) -> Self {
        Self(features.iter().fold(0, |set, f| set | Self::bit(*f)))
    }

    /// Returns whether the set holds `feature`.
    #[must_use]
    pub const fn has(self, feature: CpuFeature) -> bool {
        self.0 & Self::bit(feature) != 0
    }

    /// Returns the features held, in [`CpuFeature::ALL`]'s order.
    pub fn iter(self) -> impl Iterator<Item = CpuFeature> {
        CpuFeature::ALL.iter().copied().filter(move |f| self.has(*f))
    }

    /// Returns the CPUID leaf `eax`, subleaf `ecx`, as `[eax, ebx, ecx, edx]` with the bit of each
    /// feature held set, and every bit no held feature names clear.
    #[must_use]
    pub fn leaf(self, eax: u32, ecx: u32) -> [u32; 4] {
        let mut words = [0; 4];
        for f in self.iter() {
            let (leaf, sub, reg, bit) = f.cpuid_bit();
            if (leaf, sub) == (eax, ecx) {
                words[reg] |= 1 << bit;
            }
        }
        words
    }

    const fn bit(feature: CpuFeature) -> u64 {
        1 << feature as u32
    }
}

impl FromIterator<CpuFeature> for CpuFeatures {
    fn from_iter<I: IntoIterator<Item = CpuFeature>>(iter: I) -> Self {
        Self(iter.into_iter().fold(0, |set, f| set | Self::bit(f)))
    }
}

impl fmt::Debug for CpuFeatures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter().map(CpuFeature::name)).finish()
    }
}

const _: () = assert!(CpuFeature::ALL.len() <= 64, "a `CpuFeatures` is one bit per feature in a `u64`");
