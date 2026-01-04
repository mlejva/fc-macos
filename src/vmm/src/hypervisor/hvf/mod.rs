// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! Apple Hypervisor.framework (HVF) backend for ARM64 virtualization.
//!
//! This module provides virtualization support on macOS using Apple's
//! Hypervisor.framework. It implements the common hypervisor abstraction
//! traits for VM and vCPU management.
//!
//! # Requirements
//!
//! - macOS 11.0 (Big Sur) or later on Apple Silicon
//! - The `com.apple.security.hypervisor` entitlement must be set
//! - The binary must be code-signed
//!
//! # Thread Model
//!
//! Hypervisor.framework binds each vCPU to the thread that created it.
//! The vCPU can only be run from that thread. This is enforced at runtime.

pub mod sys;
mod vm;
mod vcpu;
mod gic;

#[cfg(test)]
mod tests;

pub use vm::HvfVm;
pub use vcpu::HvfVcpu;
pub use gic::HvfGic;

use crate::hypervisor::HypervisorError;

/// Check if Hypervisor.framework is available on this system.
///
/// This checks the `kern.hv_support` sysctl to determine if the
/// hypervisor is available.
pub fn is_available() -> bool {
    use std::ffi::CStr;

    unsafe {
        let mut value: i32 = 0;
        let mut size = std::mem::size_of::<i32>();
        let name = CStr::from_bytes_with_nul(b"kern.hv_support\0").unwrap();

        let ret = libc::sysctlbyname(
            name.as_ptr(),
            &mut value as *mut i32 as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        );

        ret == 0 && value == 1
    }
}

/// Get the host CPU type for ARM64.
pub fn get_host_cpu_type() -> Result<u64, HypervisorError> {
    // On Apple Silicon, we can read MIDR_EL1 after creating a vCPU
    // For now, return a generic ARM Cortex-A value
    // This will be populated from actual hardware when vCPU is created
    Ok(0x00000000_410fd0c0) // Generic ARM Cortex-A76 like value
}
