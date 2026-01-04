// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! macOS boot process for HVF-based VMs.
//!
//! This module provides the boot process for booting Linux on Apple Silicon
//! using Hypervisor.framework.

use std::fs::File;
use std::sync::{Arc, Mutex};

use linux_loader::loader::pe::PE as Loader;
use linux_loader::loader::{Cmdline, KernelLoader};
use vm_memory::{Bytes, GuestAddress, GuestMemory};

use crate::arch::aarch64::layout;
use crate::arch::{BootProtocol, EntryPoint};
use crate::devices::legacy::{SerialDevice, SerialOut};
use crate::hypervisor::{Aarch64Reg, Aarch64SysReg};
use crate::vstate::bus::Bus;
use crate::vstate::hvf_vcpu::HvfVcpuWrapper;
use crate::vstate::hvf_vm::HvfVmWrapper;
use crate::vstate::memory::GuestMemoryMmap;

/// Errors during macOS boot process.
#[derive(Debug, thiserror::Error)]
pub enum MacOsBootError {
    /// Failed to create VM.
    #[error("Failed to create VM: {0}")]
    VmCreate(#[from] crate::vstate::hvf_vm::HvfVmError),
    /// Failed to load kernel.
    #[error("Failed to load kernel: {0}")]
    KernelLoad(String),
    /// Failed to create FDT.
    #[error("Failed to create FDT: {0}")]
    FdtCreate(String),
    /// Memory error.
    #[error("Memory error: {0}")]
    Memory(String),
    /// vCPU error.
    #[error("vCPU error: {0}")]
    Vcpu(#[from] crate::vstate::hvf_vcpu::HvfVcpuError),
    /// Hypervisor error.
    #[error("Hypervisor error: {0}")]
    Hypervisor(#[from] crate::hypervisor::HypervisorError),
    /// IO error.
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// ARM64 PSTATE register bits for EL1h mode with interrupts masked.
/// This is the standard boot state for ARM64 Linux.
const PSTATE_FAULT_BITS_64: u64 = 0x3c5; // EL1h, DAIF masked

/// Returns the memory address where the kernel should be loaded.
pub fn get_kernel_start() -> u64 {
    layout::SYSTEM_MEM_START + layout::SYSTEM_MEM_SIZE
}

/// Returns the FDT (device tree) address at the end of guest memory.
fn get_fdt_addr(guest_memory: &GuestMemoryMmap) -> u64 {
    // Place FDT at the end of memory, aligned to 2MB boundary
    let mem_end = guest_memory
        .iter()
        .map(|r| r.start_addr().raw_value() + r.len())
        .max()
        .unwrap_or(layout::DRAM_MEM_START);

    // FDT goes at the end of memory
    mem_end.saturating_sub(layout::FDT_MAX_SIZE as u64)
}

/// Loads a kernel into guest memory.
pub fn load_kernel(
    kernel: &File,
    guest_memory: &GuestMemoryMmap,
) -> Result<EntryPoint, MacOsBootError> {
    let mut kernel_file = kernel
        .try_clone()
        .map_err(|e| MacOsBootError::KernelLoad(format!("Failed to clone kernel file: {}", e)))?;

    let entry_addr = Loader::load(
        guest_memory,
        Some(GuestAddress(get_kernel_start())),
        &mut kernel_file,
        None,
    )
    .map_err(|e| MacOsBootError::KernelLoad(format!("Kernel loader error: {}", e)))?;

    Ok(EntryPoint {
        entry_addr: entry_addr.kernel_load,
        protocol: BootProtocol::LinuxBoot,
    })
}

/// Creates a minimal FDT for booting Linux.
///
/// This creates a simplified device tree with:
/// - Memory node
/// - Chosen node (cmdline)
/// - Timer node
/// - Serial (PL011-compatible) node
pub fn create_minimal_fdt(
    guest_memory: &GuestMemoryMmap,
    cmdline: &str,
    serial_addr: u64,
) -> Result<Vec<u8>, MacOsBootError> {
    use vm_fdt::{Error as FdtError, FdtWriter};

    let mem_size: u64 = guest_memory.iter().map(|r| r.len()).sum();

    let mut fdt = FdtWriter::new().map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // Root node
    let root_node = fdt
        .begin_node("")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_u32("#address-cells", 2)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_u32("#size-cells", 2)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("compatible", "linux,dummy-virt")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // Memory node
    let mem_node = fdt
        .begin_node(&format!("memory@{:x}", layout::DRAM_MEM_START))
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("device_type", "memory")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_array_u64("reg", &[layout::DRAM_MEM_START, mem_size])
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.end_node(mem_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // Chosen node (contains cmdline and initrd info)
    let chosen_node = fdt
        .begin_node("chosen")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("bootargs", cmdline)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    // stdout-path points to our serial device
    fdt.property_string("stdout-path", "/pl011@9000000")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.end_node(chosen_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // CPUs node
    let cpus_node = fdt
        .begin_node("cpus")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_u32("#address-cells", 1)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_u32("#size-cells", 0)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    let cpu_node = fdt
        .begin_node("cpu@0")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("device_type", "cpu")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("compatible", "arm,arm-v8")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_u32("reg", 0)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("enable-method", "psci")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.end_node(cpu_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    fdt.end_node(cpus_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // Timer node (required for ARM64)
    let timer_node = fdt
        .begin_node("timer")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("compatible", "arm,armv8-timer")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    // Timer interrupts: secure phys, non-secure phys, virt, hyp
    // These are PPI interrupts (type 1), active-low level-sensitive
    fdt.property_array_u32(
        "interrupts",
        &[
            1, 13, 0xf08, // Secure physical timer
            1, 14, 0xf08, // Non-secure physical timer
            1, 11, 0xf08, // Virtual timer
            1, 10, 0xf08, // Hypervisor timer
        ],
    )
    .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_null("always-on")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.end_node(timer_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // PSCI node (required for CPU bringup)
    let psci_node = fdt
        .begin_node("psci")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("compatible", "arm,psci-1.0")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("method", "hvc")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.end_node(psci_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    // PL011 Serial node
    let serial_node = fdt
        .begin_node(&format!("pl011@{:x}", serial_addr))
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_string("compatible", "arm,pl011\0arm,primecell")
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_array_u64("reg", &[serial_addr, 0x1000])
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.property_u32("clock-frequency", 24000000)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;
    fdt.end_node(serial_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    fdt.end_node(root_node)
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))?;

    fdt.finish()
        .map_err(|e| MacOsBootError::FdtCreate(format!("{:?}", e)))
}

/// Configures the vCPU boot registers for ARM64 Linux boot.
///
/// Sets up:
/// - PC = kernel entry point
/// - X0 = FDT address (as per ARM64 Linux boot protocol)
/// - CPSR/PSTATE = EL1h with DAIF masked
pub fn setup_boot_regs(
    vcpu: &mut HvfVcpuWrapper,
    entry_addr: u64,
    fdt_addr: u64,
) -> Result<(), MacOsBootError> {
    // Set PSTATE to EL1h with DAIF masked
    vcpu.set_reg(Aarch64Reg::Cpsr, PSTATE_FAULT_BITS_64)?;

    // Set PC to kernel entry point
    vcpu.set_reg(Aarch64Reg::Pc, entry_addr)?;

    // Set X0 to FDT address (ARM64 boot protocol)
    vcpu.set_reg(Aarch64Reg::X0, fdt_addr)?;

    // Clear other registers
    vcpu.set_reg(Aarch64Reg::X1, 0)?;
    vcpu.set_reg(Aarch64Reg::X2, 0)?;
    vcpu.set_reg(Aarch64Reg::X3, 0)?;

    Ok(())
}

/// Creates a serial device for console output.
pub fn create_serial_device() -> Result<SerialDevice, MacOsBootError> {
    let serial = SerialDevice::new(Some(std::io::stdin()), SerialOut::Stdout(std::io::stdout()))?;
    Ok(serial)
}

/// High-level function to configure boot for a macOS HVF VM.
pub fn configure_boot(
    vm: &mut HvfVmWrapper,
    vcpu: &mut HvfVcpuWrapper,
    kernel_path: &std::path::Path,
    cmdline: &str,
) -> Result<(), MacOsBootError> {
    // Load kernel
    let kernel_file = File::open(kernel_path)
        .map_err(|e| MacOsBootError::KernelLoad(format!("Failed to open kernel: {}", e)))?;

    let entry_point = load_kernel(&kernel_file, vm.guest_memory())?;

    log::info!(
        "Kernel loaded at {:#x}, entry point: {:#x}",
        get_kernel_start(),
        entry_point.entry_addr.raw_value()
    );

    // Create FDT
    let serial_addr = layout::SERIAL_MEM_START;
    let fdt = create_minimal_fdt(vm.guest_memory(), cmdline, serial_addr)?;

    // Write FDT to guest memory
    let fdt_addr = get_fdt_addr(vm.guest_memory());
    vm.guest_memory()
        .write_slice(&fdt, GuestAddress(fdt_addr))
        .map_err(|e| MacOsBootError::Memory(format!("Failed to write FDT: {}", e)))?;

    log::info!("FDT written at {:#x} ({} bytes)", fdt_addr, fdt.len());

    // Setup serial device
    let serial = create_serial_device()?;
    vm.mmio_bus()
        .insert(Arc::new(Mutex::new(serial)), serial_addr, 0x1000)
        .map_err(|e| MacOsBootError::Memory(format!("Failed to register serial: {:?}", e)))?;

    log::info!("Serial device registered at {:#x}", serial_addr);

    // Setup boot registers
    setup_boot_regs(vcpu, entry_point.entry_addr.raw_value(), fdt_addr)?;

    log::info!("Boot registers configured");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_kernel_start() {
        let addr = get_kernel_start();
        assert!(addr >= layout::DRAM_MEM_START);
    }
}
