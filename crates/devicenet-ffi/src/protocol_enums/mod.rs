//! Canonical CIP, `DeviceNet`, Semiconductor, MFC, and EMFC C-ABI protocol enum definitions.
//!
//! All four standard protocol C headers (`devicenet_cip.h`, `devicenet_semiconductor.h`,
//! `devicenet_mfc.h`, and `devicenet_emfc.h`) are generated directly from these modules by
//! `scripts/gen-headers.ps1` via `cbindgen`. Every value is checked at compile time against the
//! corresponding Rust protocol crate so C and Rust values cannot drift.

pub mod cip;
#[cfg(feature = "emfc")]
pub mod emfc;
#[cfg(feature = "mfc")]
pub mod mfc;
#[cfg(any(feature = "mfc", feature = "emfc"))]
pub mod semiconductor;
