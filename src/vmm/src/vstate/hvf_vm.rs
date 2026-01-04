// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! HVF-based Virtual Machine implementation for macOS.
//!
//! This module provides a simplified VM wrapper for booting Linux on Apple Silicon
//! using Hypervisor.framework.

use std::sync::Arc;

use vm_memory::{GuestAddress, GuestMemory, GuestMemoryRegion};

use crate::hypervisor::hvf::{HvfGic, HvfVm};
use crate::hypervisor::{HypervisorError, MemoryPermissions};
use crate::vstate::bus::Bus;
use crate::vstate::hvf_vcpu::HvfVcpuWrapper;
use crate::vstate::memory::GuestMemoryMmap;

/// Error type for HVF VM operations.
#[derive(Debug, thiserror::Error)]
pub enum HvfVmError {
    /// Hypervisor error.
    #[error("Hypervisor error: {0}")]
    Hypervisor(#[from] HypervisorError),
    /// Memory error.
    #[error("Memory error: {0}")]
    Memory(String),
    /// vCPU creation error.
    #[error("vCPU creation error: {0}")]
    VcpuCreate(String),
}

/// Virtual Machine using Apple's Hypervisor.framework.
pub struct HvfVmWrapper {
    /// The underlying HVF VM.
    inner: Arc<HvfVm>,
    /// Guest memory.
    guest_memory: GuestMemoryMmap,
    /// MMIO bus for device emulation.
    mmio_bus: Arc<Bus>,
    /// GIC stub for interrupt management.
    gic: Option<HvfGic>,
}

impl HvfVmWrapper {
    /// Creates a new HVF-based VM.
    pub fn new() -> Result<Self, HvfVmError> {
        let inner = HvfVm::new()?;

        Ok(Self {
            inner,
            guest_memory: GuestMemoryMmap::default(),
            mmio_bus: Arc::new(Bus::new()),
            gic: None,
        })
    }

    /// Registers guest memory regions with the hypervisor.
    ///
    /// Maps each memory region into the guest physical address space.
    pub fn register_guest_memory(
        &mut self,
        guest_memory: GuestMemoryMmap,
    ) -> Result<(), HvfVmError> {
        // Map each region into the guest physical address space
        for region in guest_memory.iter() {
            let guest_addr = region.start_addr().raw_value();
            let host_addr = region.as_ptr() as *mut u8;
            let size = region.len() as usize;

            self.inner
                .map_memory(guest_addr, host_addr, size, MemoryPermissions::READ_WRITE_EXECUTE)?;
        }

        self.guest_memory = guest_memory;
        Ok(())
    }

    /// Creates a vCPU for this VM.
    ///
    /// Note: On HVF, the vCPU is bound to the creating thread.
    pub fn create_vcpu(&self, index: u8) -> Result<HvfVcpuWrapper, HvfVmError> {
        let vcpu = self.inner.create_vcpu(index)?;
        Ok(HvfVcpuWrapper::new(vcpu, Arc::clone(&self.mmio_bus)))
    }

    /// Sets up the GIC (stub for HVF).
    pub fn setup_gic(&mut self, vcpu_count: u8) -> Result<(), HvfVmError> {
        self.gic = Some(HvfGic::new(vcpu_count)?);
        Ok(())
    }

    /// Gets a reference to the guest memory.
    pub fn guest_memory(&self) -> &GuestMemoryMmap {
        &self.guest_memory
    }

    /// Gets a reference to the MMIO bus.
    pub fn mmio_bus(&self) -> &Arc<Bus> {
        &self.mmio_bus
    }

    /// Gets the GIC (if set up).
    pub fn gic(&self) -> Option<&HvfGic> {
        self.gic.as_ref()
    }

    /// Gets a reference to the inner HVF VM.
    pub fn inner(&self) -> &Arc<HvfVm> {
        &self.inner
    }

    /// Translates a guest physical address to a host virtual address.
    ///
    /// Returns None if the address is not mapped.
    pub fn translate_gpa(&self, gpa: u64, size: usize) -> Option<*mut u8> {
        self.guest_memory
            .find_region(GuestAddress(gpa))
            .and_then(|region| {
                let offset = gpa - region.start_addr().raw_value();
                if offset + size as u64 <= region.len() {
                    // SAFETY: We've verified the address is within the region bounds
                    Some(unsafe { region.as_ptr().add(offset as usize) as *mut u8 })
                } else {
                    None
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_hvf_vm_create() {
        let vm = HvfVmWrapper::new().expect("Failed to create VM");
        assert!(vm.inner().vcpu_count() == 0);
    }
}
