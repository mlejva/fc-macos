// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! Comprehensive tests for the HVF (Hypervisor.framework) implementation.
//!
//! These tests verify the correct functioning of the macOS virtualization
//! backend. Most tests require the `com.apple.security.hypervisor` entitlement
//! and will be skipped if running without proper code signing.
//!
//! To run these tests:
//! ```bash
//! cargo build --target aarch64-apple-darwin --features hvf
//! codesign --sign - --force --entitlements=entitlements.plist target/aarch64-apple-darwin/debug/deps/vmm-*
//! cargo test --target aarch64-apple-darwin --features hvf -- --ignored
//! ```

#![cfg(test)]
#![cfg(target_os = "macos")]
#![cfg(target_arch = "aarch64")]

use crate::hypervisor::hvf::{HvfGic, HvfVcpu, HvfVm, is_available};
use crate::hypervisor::{Aarch64Reg, MemoryPermissions, VcpuExit};

/// Page size on Apple Silicon (16KB).
const PAGE_SIZE: usize = 16384;

/// Helper to allocate page-aligned memory using mmap.
/// HVF requires memory to be allocated with mmap, not heap allocations.
/// On Apple Silicon, the page size is 16KB (not 4KB like on x86).
fn alloc_page_aligned(size: usize) -> *mut u8 {
    unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if ptr == libc::MAP_FAILED {
            panic!("mmap failed: {}", std::io::Error::last_os_error());
        }
        // Zero the memory
        std::ptr::write_bytes(ptr as *mut u8, 0, size);
        ptr as *mut u8
    }
}

/// Helper to deallocate mmap'd memory.
unsafe fn dealloc_page_aligned(ptr: *mut u8, size: usize) {
    // SAFETY: ptr was allocated by mmap with the specified size
    let ret = unsafe { libc::munmap(ptr as *mut libc::c_void, size) };
    if ret != 0 {
        panic!("munmap failed: {}", std::io::Error::last_os_error());
    }
}

// =============================================================================
// Basic Availability Tests
// =============================================================================

#[test]
fn test_hypervisor_availability_check() {
    // This should work regardless of entitlements - it just checks the sysctl
    let available = is_available();
    println!("Hypervisor.framework available: {}", available);

    // On Apple Silicon Macs, this should be true
    #[cfg(target_arch = "aarch64")]
    {
        // Don't fail the test if not available, but log it
        if !available {
            eprintln!("WARNING: Hypervisor.framework not available. Most tests will be skipped.");
        }
    }
}

// =============================================================================
// VM Lifecycle Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vm_create_and_destroy() {
    let vm = HvfVm::new().expect("Failed to create VM");
    assert_eq!(vm.vcpu_count(), 0);
    assert!(vm.memory_regions().is_empty());
    drop(vm);
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vm_memory_mapping() {
    let vm = HvfVm::new().expect("Failed to create VM");

    // Allocate page-aligned memory (16KB on Apple Silicon)
    let size = PAGE_SIZE;
    let host_addr = alloc_page_aligned(size);
    assert!(!host_addr.is_null());

    // Map as read-write
    // Use a reasonable IPA (0x4000_0000 is typical ARM64 RAM base)
    let guest_addr = 0x4000_0000u64;
    vm.map_memory(guest_addr, host_addr, size, MemoryPermissions::READ_WRITE)
        .expect("Failed to map memory");

    // Verify tracking
    let regions = vm.memory_regions();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0], (guest_addr, size));

    // Unmap
    vm.unmap_memory(guest_addr, size)
        .expect("Failed to unmap memory");
    assert!(vm.memory_regions().is_empty());

    // Clean up
    unsafe { dealloc_page_aligned(host_addr, size) };
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vm_multiple_memory_regions() {
    let vm = HvfVm::new().expect("Failed to create VM");

    // Map multiple regions (16KB each on Apple Silicon)
    let size = PAGE_SIZE;
    let addrs: Vec<*mut u8> = (0..4).map(|_| alloc_page_aligned(size)).collect();

    // Use IPAs starting at 0x4000_0000 with PAGE_SIZE spacing
    let base_ipa = 0x4000_0000u64;
    for (i, &addr) in addrs.iter().enumerate() {
        let guest_addr = base_ipa + (i as u64) * (PAGE_SIZE as u64);
        vm.map_memory(guest_addr, addr, size, MemoryPermissions::READ_WRITE_EXECUTE)
            .expect("Failed to map memory");
    }

    assert_eq!(vm.memory_regions().len(), 4);

    // Unmap all
    for i in 0..4 {
        let guest_addr = base_ipa + (i as u64) * (PAGE_SIZE as u64);
        vm.unmap_memory(guest_addr, size)
            .expect("Failed to unmap memory");
    }

    // Clean up
    for &addr in &addrs {
        unsafe { dealloc_page_aligned(addr, size) };
    }
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vm_memory_protection_change() {
    let vm = HvfVm::new().expect("Failed to create VM");

    let size = PAGE_SIZE;
    let host_addr = alloc_page_aligned(size);
    let guest_addr = 0x4000_0000u64;

    // Map as read-only
    vm.map_memory(guest_addr, host_addr, size, MemoryPermissions::READ)
        .expect("Failed to map memory");

    // Change to read-write
    vm.protect_memory(guest_addr, size, MemoryPermissions::READ_WRITE)
        .expect("Failed to change protection");

    // Clean up
    vm.unmap_memory(guest_addr, size).unwrap();
    unsafe { dealloc_page_aligned(host_addr, size) };
}

// =============================================================================
// vCPU Lifecycle Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_create() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    assert_eq!(vcpu.index(), 0);
    assert_eq!(vcpu.bound_thread(), std::thread::current().id());
    assert_eq!(vm.vcpu_count(), 1);

    drop(vcpu);
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_multiple() {
    use std::sync::Arc;
    use std::thread;

    let vm = Arc::new(HvfVm::new().expect("Failed to create VM"));

    // HVF binds each vCPU to its creating thread.
    // Create vCPU 0 on the main thread
    let vcpu0 = vm.create_vcpu(0).expect("Failed to create vCPU 0");
    assert_eq!(vcpu0.index(), 0);

    // Create vCPU 1 on a separate thread
    let vm_clone = Arc::clone(&vm);
    let handle = thread::spawn(move || {
        let vcpu1 = vm_clone.create_vcpu(1).expect("Failed to create vCPU 1");
        assert_eq!(vcpu1.index(), 1);
        // vCPU must be dropped on its creating thread
        drop(vcpu1);
    });

    handle.join().expect("Thread panicked");
    assert_eq!(vm.vcpu_count(), 2);

    drop(vcpu0);
}

// =============================================================================
// vCPU Register Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_general_registers() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Test X0-X28
    for i in 0..=28 {
        let reg = match i {
            0 => Aarch64Reg::X0,
            1 => Aarch64Reg::X1,
            2 => Aarch64Reg::X2,
            3 => Aarch64Reg::X3,
            4 => Aarch64Reg::X4,
            5 => Aarch64Reg::X5,
            6 => Aarch64Reg::X6,
            7 => Aarch64Reg::X7,
            8 => Aarch64Reg::X8,
            9 => Aarch64Reg::X9,
            10 => Aarch64Reg::X10,
            11 => Aarch64Reg::X11,
            12 => Aarch64Reg::X12,
            13 => Aarch64Reg::X13,
            14 => Aarch64Reg::X14,
            15 => Aarch64Reg::X15,
            16 => Aarch64Reg::X16,
            17 => Aarch64Reg::X17,
            18 => Aarch64Reg::X18,
            19 => Aarch64Reg::X19,
            20 => Aarch64Reg::X20,
            21 => Aarch64Reg::X21,
            22 => Aarch64Reg::X22,
            23 => Aarch64Reg::X23,
            24 => Aarch64Reg::X24,
            25 => Aarch64Reg::X25,
            26 => Aarch64Reg::X26,
            27 => Aarch64Reg::X27,
            28 => Aarch64Reg::X28,
            _ => unreachable!(),
        };

        let value = 0x1234_5678_9ABC_DEF0 + i as u64;
        vcpu.set_reg(reg, value).expect("Failed to set register");
        let read_value = vcpu.get_reg(reg).expect("Failed to get register");
        assert_eq!(read_value, value, "Register X{} mismatch", i);
    }
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_pc_register() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Set PC to a kernel entry point
    let entry_point = 0x8000_0000u64;
    vcpu.set_reg(Aarch64Reg::Pc, entry_point)
        .expect("Failed to set PC");

    let pc = vcpu.get_reg(Aarch64Reg::Pc).expect("Failed to get PC");
    assert_eq!(pc, entry_point);
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_cpsr_register() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Set CPSR to EL1h (handler mode)
    // 0x3C5 = EL1h with DAIF masked
    let cpsr = 0x3C5u64;
    vcpu.set_reg(Aarch64Reg::Cpsr, cpsr)
        .expect("Failed to set CPSR");

    let read_cpsr = vcpu.get_reg(Aarch64Reg::Cpsr).expect("Failed to get CPSR");
    // Note: Some bits may be reserved/read-only, so we check the EL bits
    assert_eq!(read_cpsr & 0xF, cpsr & 0xF, "EL mode mismatch");
}

// =============================================================================
// vCPU Run Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_run_hlt() {
    let vm = HvfVm::new().expect("Failed to create VM");

    // Allocate memory for code (16KB on Apple Silicon)
    let size = PAGE_SIZE;
    let host_addr = alloc_page_aligned(size);

    // Write a WFI instruction (will cause HLT exit)
    // WFI: 0xD503_207F
    let wfi: [u8; 4] = [0x7F, 0x20, 0x03, 0xD5];
    unsafe {
        std::ptr::copy_nonoverlapping(wfi.as_ptr(), host_addr, 4);
    }

    // Map the code
    let code_addr = 0x8000_0000u64;
    vm.map_memory(code_addr, host_addr, size, MemoryPermissions::READ_EXECUTE)
        .expect("Failed to map code");

    // Create and configure vCPU
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
    vcpu.set_reg(Aarch64Reg::Pc, code_addr)
        .expect("Failed to set PC");
    vcpu.set_reg(Aarch64Reg::Cpsr, 0x3C5)
        .expect("Failed to set CPSR");

    // Run until exit
    let exit = vcpu.run().expect("Failed to run vCPU");

    // Should exit with HLT
    match exit {
        VcpuExit::Hlt => println!("Got expected HLT exit"),
        other => panic!("Unexpected exit: {:?}", other),
    }

    // Clean up
    drop(vcpu);
    vm.unmap_memory(code_addr, size).unwrap();
    unsafe { dealloc_page_aligned(host_addr, size) };
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_mmio_read() {
    let vm = HvfVm::new().expect("Failed to create VM");

    // Allocate memory for code (16KB on Apple Silicon)
    let code_size = PAGE_SIZE;
    let code_addr_host = alloc_page_aligned(code_size);

    // Write: LDR X0, [X1]
    // This will try to read from the address in X1
    // LDR X0, [X1]: 0xF940_0020
    let ldr: [u8; 4] = [0x20, 0x00, 0x40, 0xF9];
    unsafe {
        std::ptr::copy_nonoverlapping(ldr.as_ptr(), code_addr_host, 4);
    }

    // Map the code
    let code_addr = 0x8000_0000u64;
    vm.map_memory(
        code_addr,
        code_addr_host,
        code_size,
        MemoryPermissions::READ_EXECUTE,
    )
    .expect("Failed to map code");

    // Create and configure vCPU
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
    vcpu.set_reg(Aarch64Reg::Pc, code_addr)
        .expect("Failed to set PC");
    vcpu.set_reg(Aarch64Reg::Cpsr, 0x3C5)
        .expect("Failed to set CPSR");

    // Set X1 to an unmapped MMIO address
    let mmio_addr = 0x4000_0000u64;
    vcpu.set_reg(Aarch64Reg::X1, mmio_addr)
        .expect("Failed to set X1");

    // Run until exit
    let exit = vcpu.run().expect("Failed to run vCPU");

    // Should exit with MMIO read
    match exit {
        VcpuExit::MmioRead { addr, len } => {
            println!("Got MMIO read at {:#x}, {} bytes", addr, len);
            assert_eq!(addr, mmio_addr);
            assert_eq!(len, 8); // 64-bit read

            // Complete the read with a value
            vcpu.complete_mmio_read(&0xDEAD_BEEFu64.to_le_bytes())
                .expect("Failed to complete MMIO read");
        }
        other => panic!("Unexpected exit: {:?}", other),
    }

    // Clean up
    drop(vcpu);
    vm.unmap_memory(code_addr, code_size).unwrap();
    unsafe { dealloc_page_aligned(code_addr_host, code_size) };
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_mmio_write() {
    let vm = HvfVm::new().expect("Failed to create VM");

    // Allocate memory for code (16KB on Apple Silicon)
    let code_size = PAGE_SIZE;
    let code_addr_host = alloc_page_aligned(code_size);

    // Write: STR X0, [X1]
    // This will try to write X0 to the address in X1
    // STR X0, [X1]: 0xF900_0020
    let str_instr: [u8; 4] = [0x20, 0x00, 0x00, 0xF9];
    unsafe {
        std::ptr::copy_nonoverlapping(str_instr.as_ptr(), code_addr_host, 4);
    }

    // Map the code
    let code_addr = 0x8000_0000u64;
    vm.map_memory(
        code_addr,
        code_addr_host,
        code_size,
        MemoryPermissions::READ_EXECUTE,
    )
    .expect("Failed to map code");

    // Create and configure vCPU
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
    vcpu.set_reg(Aarch64Reg::Pc, code_addr)
        .expect("Failed to set PC");
    vcpu.set_reg(Aarch64Reg::Cpsr, 0x3C5)
        .expect("Failed to set CPSR");

    // Set X0 to a value to write
    let write_value = 0xCAFE_BABEu64;
    vcpu.set_reg(Aarch64Reg::X0, write_value)
        .expect("Failed to set X0");

    // Set X1 to an unmapped MMIO address
    let mmio_addr = 0x4000_0000u64;
    vcpu.set_reg(Aarch64Reg::X1, mmio_addr)
        .expect("Failed to set X1");

    // Run until exit
    let exit = vcpu.run().expect("Failed to run vCPU");

    // Should exit with MMIO write
    match exit {
        VcpuExit::MmioWrite { addr, data } => {
            println!("Got MMIO write at {:#x}, data: {:?}", addr, data);
            assert_eq!(addr, mmio_addr);

            // Check the written data
            let written_value = u64::from_le_bytes(data.try_into().unwrap_or([0; 8]));
            assert_eq!(written_value, write_value);

            // Complete the write
            vcpu.complete_mmio_write()
                .expect("Failed to complete MMIO write");
        }
        other => panic!("Unexpected exit: {:?}", other),
    }

    // Clean up
    drop(vcpu);
    vm.unmap_memory(code_addr, code_size).unwrap();
    unsafe { dealloc_page_aligned(code_addr_host, code_size) };
}

// =============================================================================
// vCPU Timer Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_vtimer_mask() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Initially not masked
    let masked = vcpu.get_vtimer_mask().expect("Failed to get vtimer mask");
    println!("Initial vtimer mask: {}", masked);

    // Mask the timer
    vcpu.set_vtimer_mask(true)
        .expect("Failed to set vtimer mask");
    let masked = vcpu.get_vtimer_mask().expect("Failed to get vtimer mask");
    assert!(masked, "vtimer should be masked");

    // Unmask the timer
    vcpu.set_vtimer_mask(false)
        .expect("Failed to set vtimer mask");
    let masked = vcpu.get_vtimer_mask().expect("Failed to get vtimer mask");
    assert!(!masked, "vtimer should not be masked");
}

// =============================================================================
// GIC Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_gic_create() {
    let vm = HvfVm::new().expect("Failed to create VM");

    // Create a vCPU first (required before GIC)
    let _vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Create the GIC
    let gic = HvfGic::new(1).expect("Failed to create GIC");
    assert_eq!(gic.vcpu_count(), 1);

    drop(gic);
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_gic_send_spi() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let _vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
    let gic = HvfGic::new(1).expect("Failed to create GIC");

    // Send an SPI (interrupt ID 33 = serial)
    // NOTE: This will return NotSupported since hv_gic APIs aren't available
    let result = gic.send_spi(33);
    println!("send_spi result: {:?}", result);
    // The stub implementation returns NotSupported
    assert!(result.is_err());
}

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_gic_invalid_spi() {
    let vm = HvfVm::new().expect("Failed to create VM");
    let _vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
    let gic = HvfGic::new(1).expect("Failed to create GIC");

    // Try to send an invalid SPI (< 32)
    let result = gic.send_spi(16);
    assert!(result.is_err(), "Should reject SPI < 32");

    // Try to send an invalid SPI (> 1019)
    let result = gic.send_spi(1020);
    assert!(result.is_err(), "Should reject SPI > 1019");
}

// =============================================================================
// Integration Tests
// =============================================================================

#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_full_vm_setup() {
    // This test sets up a VM similar to what would be needed to boot a kernel

    let vm = HvfVm::new().expect("Failed to create VM");

    // Map memory regions
    let ram_size = 64 * 1024 * 1024; // 64 MB
    let ram_host = alloc_page_aligned(ram_size);
    let ram_guest = 0x4000_0000u64;

    vm.map_memory(ram_guest, ram_host, ram_size, MemoryPermissions::READ_WRITE_EXECUTE)
        .expect("Failed to map RAM");

    // Create vCPU
    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Set up boot registers
    let kernel_entry = ram_guest + 0x80000; // Typical Linux kernel offset
    vcpu.set_reg(Aarch64Reg::Pc, kernel_entry)
        .expect("Failed to set PC");
    vcpu.set_reg(Aarch64Reg::Cpsr, 0x3C5)
        .expect("Failed to set CPSR");

    // X0 = FDT address (in a real scenario)
    vcpu.set_reg(Aarch64Reg::X0, ram_guest)
        .expect("Failed to set X0");

    // Create GIC
    let _gic = HvfGic::new(1).expect("Failed to create GIC");

    // Verify setup
    let pc = vcpu.get_reg(Aarch64Reg::Pc).unwrap();
    assert_eq!(pc, kernel_entry);

    let x0 = vcpu.get_reg(Aarch64Reg::X0).unwrap();
    assert_eq!(x0, ram_guest);

    println!("Full VM setup successful!");
    println!("  RAM: {:#x} ({} MB)", ram_guest, ram_size / 1024 / 1024);
    println!("  Kernel entry: {:#x}", kernel_entry);
    println!("  FDT address: {:#x}", x0);

    // Clean up
    drop(vcpu);
    vm.unmap_memory(ram_guest, ram_size).unwrap();
    unsafe { dealloc_page_aligned(ram_host, ram_size) };
}

// =============================================================================
// Trait Implementation Tests
// =============================================================================

/// Tests that HvfVm implements VmTrait correctly
#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vm_trait_implementation() {
    use crate::hypervisor::VmTrait;

    let vm = HvfVm::new().expect("Failed to create VM");

    // Allocate memory
    let size = PAGE_SIZE;
    let host_addr = alloc_page_aligned(size);
    let guest_addr = 0x4000_0000u64;

    // Test map_memory via trait
    <HvfVm as VmTrait>::map_memory(
        &vm,
        guest_addr,
        host_addr,
        size,
        MemoryPermissions::READ_WRITE,
    )
    .expect("VmTrait::map_memory failed");

    // Verify mapping exists
    let regions = vm.memory_regions();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0], (guest_addr, size));

    // Test create_vcpu via trait
    let vcpu = <HvfVm as VmTrait>::create_vcpu(&vm, 0).expect("VmTrait::create_vcpu failed");
    assert_eq!(vcpu.index(), 0);

    // Test unmap_memory via trait
    drop(vcpu);
    <HvfVm as VmTrait>::unmap_memory(&vm, guest_addr, size).expect("VmTrait::unmap_memory failed");

    // Verify mapping removed
    let regions = vm.memory_regions();
    assert!(regions.is_empty());

    // Clean up
    unsafe { dealloc_page_aligned(host_addr, size) };
}

/// Tests that HvfVcpu implements VcpuTrait correctly
#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_vcpu_trait_implementation() {
    use crate::hypervisor::VcpuTrait;

    let vm = HvfVm::new().expect("Failed to create VM");

    // Map some memory for code
    let size = PAGE_SIZE;
    let host_addr = alloc_page_aligned(size);
    let code_addr = 0x8000_0000u64;

    // Write WFI instruction: 0xD503_207F
    let wfi_instr: [u8; 4] = [0x7F, 0x20, 0x03, 0xD5];
    unsafe {
        std::ptr::copy_nonoverlapping(wfi_instr.as_ptr(), host_addr, 4);
    }

    vm.map_memory(code_addr, host_addr, size, MemoryPermissions::READ_EXECUTE)
        .expect("Failed to map code");

    let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

    // Test set_reg via trait
    <HvfVcpu as VcpuTrait>::set_reg(&mut vcpu, Aarch64Reg::Pc, code_addr)
        .expect("VcpuTrait::set_reg PC failed");
    <HvfVcpu as VcpuTrait>::set_reg(&mut vcpu, Aarch64Reg::Cpsr, 0x3C5)
        .expect("VcpuTrait::set_reg CPSR failed");
    <HvfVcpu as VcpuTrait>::set_reg(&mut vcpu, Aarch64Reg::X0, 0xDEADBEEF)
        .expect("VcpuTrait::set_reg X0 failed");

    // Test get_reg via trait
    let pc = <HvfVcpu as VcpuTrait>::get_reg(&vcpu, Aarch64Reg::Pc)
        .expect("VcpuTrait::get_reg PC failed");
    assert_eq!(pc, code_addr);

    let x0 = <HvfVcpu as VcpuTrait>::get_reg(&vcpu, Aarch64Reg::X0)
        .expect("VcpuTrait::get_reg X0 failed");
    assert_eq!(x0, 0xDEADBEEF);

    // Test set_sys_reg and get_sys_reg via trait
    use crate::hypervisor::Aarch64SysReg;
    let vbar_value = 0x1000u64;
    <HvfVcpu as VcpuTrait>::set_sys_reg(&mut vcpu, Aarch64SysReg::VbarEl1, vbar_value)
        .expect("VcpuTrait::set_sys_reg failed");

    let vbar = <HvfVcpu as VcpuTrait>::get_sys_reg(&vcpu, Aarch64SysReg::VbarEl1)
        .expect("VcpuTrait::get_sys_reg failed");
    assert_eq!(vbar, vbar_value);

    // Test run via trait - should hit WFI and exit with Hlt
    let exit = <HvfVcpu as VcpuTrait>::run(&mut vcpu).expect("VcpuTrait::run failed");
    match exit {
        VcpuExit::Hlt => println!("Got expected HLT exit from VcpuTrait::run"),
        other => panic!("Unexpected exit from VcpuTrait::run: {:?}", other),
    }

    // Clean up
    drop(vcpu);
    vm.unmap_memory(code_addr, size).unwrap();
    unsafe { dealloc_page_aligned(host_addr, size) };
}

/// Tests using traits through dynamic dispatch (dyn VmTrait, dyn VcpuTrait)
#[test]
#[ignore = "Requires hypervisor entitlement - run with --ignored"]
fn test_trait_dynamic_dispatch() {
    use crate::hypervisor::VcpuTrait;
    use std::sync::Arc;

    let vm: Arc<HvfVm> = HvfVm::new().expect("Failed to create VM");

    // Allocate memory
    let size = PAGE_SIZE;
    let host_addr = alloc_page_aligned(size);
    let guest_addr = 0x4000_0000u64;

    // Map memory (VmTrait is not dyn-compatible due to Sized bound, use directly)
    vm.map_memory(guest_addr, host_addr, size, MemoryPermissions::READ_WRITE)
        .expect("map_memory failed");

    // Create vcpu
    let mut vcpu = vm.create_vcpu(0).expect("create_vcpu failed");

    // Use vcpu through &mut dyn VcpuTrait
    let vcpu_ref: &mut dyn VcpuTrait = &mut vcpu;
    vcpu_ref
        .set_reg(Aarch64Reg::X0, 42)
        .expect("set_reg via trait object failed");

    let x0 = vcpu_ref
        .get_reg(Aarch64Reg::X0)
        .expect("get_reg via trait object failed");
    assert_eq!(x0, 42);

    // Clean up
    drop(vcpu);
    vm.unmap_memory(guest_addr, size).unwrap();
    unsafe { dealloc_page_aligned(host_addr, size) };
}
