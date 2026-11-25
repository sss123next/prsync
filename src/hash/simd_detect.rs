//! Runtime CPU feature detection for SIMD-accelerated hashing.
//!
//! Uses `raw-cpuid` to query CPUID at runtime, determining which
//! SIMD instruction sets are available on the current CPU.
//!
//! # SIMD levels for xxh128
//!
//! | Level     | min. CPU               | Throughput |
//! |-----------|------------------------|-----------|
//! | AVX-512   | Ice Lake / Zen 4       | ~70 GB/s  |
//! | AVX2      | Haswell / Zen           | ~59 GB/s  |
//! | SSE4.2    | Nehalem / Bulldozer    | ~35 GB/s  |
//! | Scalar    | any x86-64             | ~15 GB/s  |
//!
//! # Note
//!
//! `xxhash-rust` uses compile-time SIMD dispatch via `-C target-cpu=native`.
//! This module provides runtime detection for future use-cases:
//! choosing between xxh128 and BLAKE3 based on SIMD availability,
//! or selecting optimal parameters for the chunker.

/// CPU feature set detected at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuFeatures {
    /// SSE4.2 (Nehalem, 2008)
    pub sse4_2: bool,
    /// AVX (Sandy Bridge, 2011)
    pub avx: bool,
    /// AVX2 (Haswell, 2013)
    pub avx2: bool,
    /// AVX-512 (Skylake-SP, 2016)
    pub avx512: bool,
    /// BMI2 (Haswell, 2013 — used by BLAKE3)
    pub bmi2: bool,
}

impl CpuFeatures {
    /// Detect CPU features at runtime by executing CPUID.
    ///
    /// Uses `raw-cpuid` which executes the actual CPUID instruction.
    /// Returns a conservative result on non-x86_64 platforms or
    /// if CPUID fails.
    #[must_use]
    pub fn detect() -> Self {
        Self::try_detect().unwrap_or(Self::conservative())
    }

    /// Try to detect features via CPUID. Returns `None` on non-x86
    /// or if the cpuid call fails.
    fn try_detect() -> Option<Self> {
        // raw-cpuid uses #[cfg(target_arch = "x86_64")] internally
        #[cfg(target_arch = "x86_64")]
        {
            let cpuid = raw_cpuid::CpuId::new();

            let features = cpuid.get_feature_info()?;

            Some(Self {
                sse4_2: features.has_sse42(),
                avx: features.has_avx(),
                avx2: cpuid
                    .get_extended_feature_info()
                    .is_some_and(|ext| ext.has_avx2()),
                avx512: cpuid
                    .get_extended_feature_info()
                    .is_some_and(|ext| ext.has_avx512f()),
                bmi2: cpuid
                    .get_extended_feature_info()
                    .is_some_and(|ext| ext.has_bmi2()),
            })
        }

        #[cfg(not(target_arch = "x86_64"))]
        {
            None
        }
    }

    /// Conservative fallback: assume no SIMD.
    #[must_use]
    pub const fn conservative() -> Self {
        Self {
            sse4_2: false,
            avx: false,
            avx2: false,
            avx512: false,
            bmi2: false,
        }
    }

    /// Human-readable summary of detected features.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.avx512 {
            parts.push("AVX-512");
        }
        if self.avx2 {
            parts.push("AVX2");
        } else if self.avx {
            parts.push("AVX");
        }
        if self.sse4_2 {
            parts.push("SSE4.2");
        }
        if self.bmi2 {
            parts.push("BMI2");
        }
        if parts.is_empty() {
            "scalar (no SIMD)".to_string()
        } else {
            parts.join(" + ")
        }
    }

    /// True if AVX2 is available (optimal for xxh128).
    #[must_use]
    pub fn has_fast_hash(&self) -> bool {
        self.avx2 || self.avx512
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_features_detect() {
        let features = CpuFeatures::detect();
        // On any modern x86-64, at least SSE4.2 should be available
        #[cfg(target_arch = "x86_64")]
        {
            // Most x86-64 CPUs support at least this
            // (but CI runners might be old)
            println!("CPU features: {}", features.summary());
        }
        // Should never panic
        let _ = features.summary();
    }

    #[test]
    fn test_conservative_fallback() {
        let f = CpuFeatures::conservative();
        assert!(!f.sse4_2);
        assert!(!f.avx2);
        assert!(!f.has_fast_hash());
    }
}
