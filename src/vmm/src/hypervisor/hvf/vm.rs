// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! HVF Virtual Machine implementation.
//!
//! This module provides the `HvfVm` type which manages a virtual machine
//! using Apple's Hypervisor.framework.

use std::collections::HashMap;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::sys::{self, hv_result, HV_MEMORY_EXEC, HV_MEMORY_READ, HV_MEMORY_WRITE};
use super::HvfVcpu;
use crate::hypervisor::{HypervisorError, MemoryPermissions, VmTrait};

/// Tracks a mapped memory region.
#[derive(Debug)]
struct MemoryRegion {
    /// Guest physical address (IPA).
    guest_addr: u64,
    /// Host virtual address.
    host_addr: *mut u8,
    /// Size in bytes.
    size: usize,
    /// Access permissions.
    permissions: MemoryPermissions,
}

// SAFETY: MemoryRegion contains raw pointers but we ensure they are valid
// for the lifetime of the region and only accessed appropriately.
unsafe impl Send for MemoryRegion {}
unsafe impl Sync for MemoryRegion {}

/// Virtual Machine backed by Apple's Hypervisor.framework.
///
/// # Thread Safety
///
/// The VM itself can be shared between threads, but vCPUs are bound to
/// the thread that created them. All vCPU operations must occur on that thread.
///
/// # Example
///
/// ```ignore
/// use crate::hypervisor::hvf::HvfVm;
///
/// let vm = HvfVm::new()?;
///
/// // Map guest memory
/// let mem = vec![0u8; 4096].into_boxed_slice();
/// let host_addr = Box::into_raw(mem) as *mut u8;
/// vm.map_memory(0x1000, host_addr, 4096, MemoryPermissions::READ_WRITE)?;
///
/// // Create a vCPU (must be run on the same thread)
/// let vcpu = vm.create_vcpu(0)?;
/// ```
pub struct HvfVm {
    /// Whether the VM has been created.
    created: AtomicBool,
    /// Mapped memory regions, keyed by guest physical address.
    memory_regions: Mutex<HashMap<u64, MemoryRegion>>,
    /// Number of vCPUs created.
    vcpu_count: Mutex<u8>,
}

impl HvfVm {
    /// Creates a new virtual machine.
    ///
    /// This calls `hv_vm_create` to initialize the hypervisor for the current process.
    /// Only one VM can exist per process.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The hypervisor is not available
    /// - A VM already exists for this process
    /// - The process lacks the `com.apple.security.hypervisor` entitlement
    pub fn new() -> Result<Arc<Self>, HypervisorError> {
        // Check if hypervisor is available
        if !super::is_available() {
            return Err(HypervisorError::NotSupported(
                "Hypervisor.framework is not available on this system".to_string(),
            ));
        }

        // Create the VM
        let ret = unsafe { sys::hv_vm_create(ptr::null_mut()) };
        hv_result(ret).map_err(|e| {
            HypervisorError::VmCreate(format!("hv_vm_create failed: {:?}", e))
        })?;

        Ok(Arc::new(Self {
            created: AtomicBool::new(true),
            memory_regions: Mutex::new(HashMap::new()),
            vcpu_count: Mutex::new(0),
        }))
    }

    /// Maps a region of host memory into the guest physical address space.
    ///
    /// # Arguments
    ///
    /// * `guest_addr` - The guest physical address (IPA) to map at
    /// * `host_addr` - Pointer to the host memory to map
    /// * `size` - Size of the region in bytes
    /// * `permissions` - Access permissions for the region
    ///
    /// # Safety
    ///
    /// The caller must ensure that:
    /// - `host_addr` points to valid memory of at least `size` bytes
    /// - The memory remains valid for as long as it's mapped
    /// - The memory is properly aligned (page-aligned recommended)
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The region overlaps with an existing mapping
    /// - The hypervisor rejects the mapping
    pub fn map_memory(
        &self,
        guest_addr: u64,
        host_addr: *mut u8,
        size: usize,
        permissions: MemoryPermissions,
    ) -> Result<(), HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::VmCreate("VM not created".to_string()));
        }

        // Convert permissions to HV flags
        let mut flags: sys::hv_memory_flags_t = 0;
        if permissions.read {
            flags |= HV_MEMORY_READ;
        }
        if permissions.write {
            flags |= HV_MEMORY_WRITE;
        }
        if permissions.execute {
            flags |= HV_MEMORY_EXEC;
        }

        // Map the memory
        let ret = unsafe { sys::hv_vm_map(host_addr as *mut _, guest_addr, size, flags) };
        hv_result(ret).map_err(|e| {
            HypervisorError::MemoryMap(format!(
                "hv_vm_map failed for IPA {:#x}, size {:#x}: {:?}",
                guest_addr, size, e
            ))
        })?;

        // Track the mapping
        let mut regions = self.memory_regions.lock().expect("Poisoned lock");
        regions.insert(
            guest_addr,
            MemoryRegion {
                guest_addr,
                host_addr,
                size,
                permissions,
            },
        );

        Ok(())
    }

    /// Unmaps a region from the guest physical address space.
    ///
    /// # Arguments
    ///
    /// * `guest_addr` - The guest physical address to unmap
    /// * `size` - Size of the region in bytes
    ///
    /// # Errors
    ///
    /// Returns an error if the region is not currently mapped.
    pub fn unmap_memory(&self, guest_addr: u64, size: usize) -> Result<(), HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::VmCreate("VM not created".to_string()));
        }

        let ret = unsafe { sys::hv_vm_unmap(guest_addr, size) };
        hv_result(ret).map_err(|e| {
            HypervisorError::MemoryUnmap(format!(
                "hv_vm_unmap failed for IPA {:#x}, size {:#x}: {:?}",
                guest_addr, size, e
            ))
        })?;

        // Remove from tracking
        let mut regions = self.memory_regions.lock().expect("Poisoned lock");
        regions.remove(&guest_addr);

        Ok(())
    }

    /// Changes the protection flags on an existing memory mapping.
    ///
    /// # Arguments
    ///
    /// * `guest_addr` - The guest physical address of the region
    /// * `size` - Size of the region in bytes
    /// * `permissions` - New access permissions
    pub fn protect_memory(
        &self,
        guest_addr: u64,
        size: usize,
        permissions: MemoryPermissions,
    ) -> Result<(), HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::VmCreate("VM not created".to_string()));
        }

        let mut flags: sys::hv_memory_flags_t = 0;
        if permissions.read {
            flags |= HV_MEMORY_READ;
        }
        if permissions.write {
            flags |= HV_MEMORY_WRITE;
        }
        if permissions.execute {
            flags |= HV_MEMORY_EXEC;
        }

        let ret = unsafe { sys::hv_vm_protect(guest_addr, size, flags) };
        hv_result(ret).map_err(|e| {
            HypervisorError::MemoryMap(format!(
                "hv_vm_protect failed for IPA {:#x}: {:?}",
                guest_addr, e
            ))
        })?;

        // Update tracking
        if let Some(region) = self
            .memory_regions
            .lock()
            .expect("Poisoned lock")
            .get_mut(&guest_addr)
        {
            region.permissions = permissions;
        }

        Ok(())
    }

    /// Creates a new vCPU for this VM.
    ///
    /// # Important
    ///
    /// The vCPU is bound to the current thread. All subsequent operations
    /// on the vCPU (including `run()`) must be performed from this thread.
    ///
    /// # Arguments
    ///
    /// * `index` - The vCPU index (0-based)
    ///
    /// # Errors
    ///
    /// Returns an error if vCPU creation fails.
    pub fn create_vcpu(self: &Arc<Self>, index: u8) -> Result<HvfVcpu, HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::VmCreate("VM not created".to_string()));
        }

        let vcpu = HvfVcpu::new(Arc::clone(self), index)?;

        // Track vCPU count
        let mut count = self.vcpu_count.lock().expect("Poisoned lock");
        *count = (*count).max(index + 1);

        Ok(vcpu)
    }

    /// Returns the number of vCPUs created.
    pub fn vcpu_count(&self) -> u8 {
        *self.vcpu_count.lock().expect("Poisoned lock")
    }

    /// Returns the list of mapped memory regions.
    pub fn memory_regions(&self) -> Vec<(u64, usize)> {
        self.memory_regions
            .lock()
            .expect("Poisoned lock")
            .values()
            .map(|r| (r.guest_addr, r.size))
            .collect()
    }
}

impl Drop for HvfVm {
    fn drop(&mut self) {
        if self.created.load(Ordering::Acquire) {
            // Note: vCPUs should be destroyed before the VM
            // The HvfVcpu Drop impl handles this

            // Unmap all memory regions
            let regions: Vec<_> = self
                .memory_regions
                .lock()
                .expect("Poisoned lock")
                .drain()
                .collect();

            for (_, region) in regions {
                let _ = unsafe { sys::hv_vm_unmap(region.guest_addr, region.size) };
            }

            // Destroy the VM
            let ret = unsafe { sys::hv_vm_destroy() };
            if ret != sys::HV_SUCCESS {
                log::error!("hv_vm_destroy failed: {}", ret);
            }

            self.created.store(false, Ordering::Release);
        }
    }
}

// Implement VmTrait for HvfVm
impl VmTrait for HvfVm {
    type Vcpu = HvfVcpu;

    fn create_vcpu(self: &Arc<Self>, index: u8) -> Result<Self::Vcpu, HypervisorError> {
        // Delegate to the inherent method
        HvfVm::create_vcpu(self, index)
    }

    fn map_memory(
        &self,
        guest_addr: u64,
        host_addr: *mut u8,
        size: usize,
        permissions: MemoryPermissions,
    ) -> Result<(), HypervisorError> {
        // Delegate to the inherent method
        HvfVm::map_memory(self, guest_addr, host_addr, size, permissions)
    }

    fn unmap_memory(&self, guest_addr: u64, size: usize) -> Result<(), HypervisorError> {
        // Delegate to the inherent method
        HvfVm::unmap_memory(self, guest_addr, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_permissions() {
        let read = MemoryPermissions::READ;
        assert!(read.read);
        assert!(!read.write);
        assert!(!read.execute);

        let rw = MemoryPermissions::READ_WRITE;
        assert!(rw.read);
        assert!(rw.write);
        assert!(!rw.execute);

        let rwx = MemoryPermissions::READ_WRITE_EXECUTE;
        assert!(rwx.read);
        assert!(rwx.write);
        assert!(rwx.execute);
    }

    // Note: The following tests require the hypervisor entitlement and
    // will be skipped if running without proper code signing.

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_vm_create_destroy() {
        let vm = HvfVm::new().expect("Failed to create VM");
        assert!(vm.created.load(Ordering::Acquire));
        drop(vm);
    }

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_memory_mapping() {
        let vm = HvfVm::new().expect("Failed to create VM");

        // Allocate page-aligned memory using mmap (required by HVF)
        // Apple Silicon uses 16KB pages
        let size = 16384;
        let host_addr = unsafe {
            let ptr = libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            );
            assert_ne!(ptr, libc::MAP_FAILED);
            ptr as *mut u8
        };

        // Map it - use a valid IPA (HVF requires reasonable guest physical addresses)
        let guest_addr = 0x4000_0000u64;
        vm.map_memory(guest_addr, host_addr, size, MemoryPermissions::READ_WRITE)
            .expect("Failed to map memory");

        // Check tracking
        let regions = vm.memory_regions();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0], (guest_addr, size));

        // Unmap it
        vm.unmap_memory(guest_addr, size).expect("Failed to unmap memory");

        // Clean up
        unsafe { libc::munmap(host_addr as *mut libc::c_void, size) };
    }

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_vcpu_create() {
        let vm = HvfVm::new().expect("Failed to create VM");
        let vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
        assert_eq!(vcpu.index(), 0);
        assert_eq!(vm.vcpu_count(), 1);
    }
}
