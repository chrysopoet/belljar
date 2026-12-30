//! belljar tuning 1: the probes' Hypervisor.framework and Mach parts, in a library so the tests reach them.
#![warn(missing_docs)]

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
/// Hypervisor.framework and Mach probe helpers.
pub mod hv;
