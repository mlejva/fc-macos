// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! Hypervisor abstraction layer for cross-platform virtualization support.
//!
//! This module provides traits that abstract over platform-specific hypervisors:
//! - Linux: KVM (Kernel Virtual Machine)
//! - macOS: Hypervisor.framework (HVF)

#[cfg(target_os = "macos")]
pub mod hvf;

use std::fmt;

/// Memory access permissions for guest memory regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPermissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl MemoryPermissions {
    pub const READ: Self = Self {
        read: true,
        write: false,
        execute: false,
    };
    pub const READ_WRITE: Self = Self {
        read: true,
        write: true,
        execute: false,
    };
    pub const READ_EXECUTE: Self = Self {
        read: true,
        write: false,
        execute: true,
    };
    pub const READ_WRITE_EXECUTE: Self = Self {
        read: true,
        write: true,
        execute: true,
    };
}

/// Exit reasons from the vCPU run loop.
///
/// These are abstracted from platform-specific exit reasons to provide
/// a common interface for the VMM layer.
#[derive(Debug, Clone)]
pub enum VcpuExit {
    /// MMIO read: the guest attempted to read from an unmapped memory region.
    MmioRead {
        /// Guest physical address of the access.
        addr: u64,
        /// Number of bytes to read.
        len: usize,
    },
    /// MMIO write: the guest attempted to write to an unmapped memory region.
    MmioWrite {
        /// Guest physical address of the access.
        addr: u64,
        /// Data being written.
        data: Vec<u8>,
    },
    /// The vCPU executed a HLT instruction.
    Hlt,
    /// The vCPU requested a shutdown.
    Shutdown,
    /// The vCPU encountered a system event (reset, shutdown, etc.).
    SystemEvent {
        event_type: u32,
    },
    /// An exception occurred in the guest.
    Exception {
        /// ARM64 Exception Syndrome Register value.
        syndrome: u64,
    },
    /// The virtual timer fired.
    VTimerActivated,
    /// Unknown or unhandled exit reason.
    Unknown(u64),
}

impl fmt::Display for VcpuExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VcpuExit::MmioRead { addr, len } => {
                write!(f, "MMIO read at {:#x}, {} bytes", addr, len)
            }
            VcpuExit::MmioWrite { addr, data } => {
                write!(f, "MMIO write at {:#x}, {} bytes", addr, data.len())
            }
            VcpuExit::Hlt => write!(f, "HLT"),
            VcpuExit::Shutdown => write!(f, "Shutdown"),
            VcpuExit::SystemEvent { event_type } => {
                write!(f, "SystemEvent({})", event_type)
            }
            VcpuExit::Exception { syndrome } => {
                write!(f, "Exception(syndrome={:#x})", syndrome)
            }
            VcpuExit::VTimerActivated => write!(f, "VTimerActivated"),
            VcpuExit::Unknown(reason) => write!(f, "Unknown({})", reason),
        }
    }
}

/// ARM64 general-purpose registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Aarch64Reg {
    X0 = 0,
    X1 = 1,
    X2 = 2,
    X3 = 3,
    X4 = 4,
    X5 = 5,
    X6 = 6,
    X7 = 7,
    X8 = 8,
    X9 = 9,
    X10 = 10,
    X11 = 11,
    X12 = 12,
    X13 = 13,
    X14 = 14,
    X15 = 15,
    X16 = 16,
    X17 = 17,
    X18 = 18,
    X19 = 19,
    X20 = 20,
    X21 = 21,
    X22 = 22,
    X23 = 23,
    X24 = 24,
    X25 = 25,
    X26 = 26,
    X27 = 27,
    X28 = 28,
    /// Frame pointer.
    Fp = 29,
    /// Link register.
    Lr = 30,
    /// Program counter.
    Pc = 31,
    /// Stack pointer.
    Sp = 32,
    /// Processor state (CPSR/PSTATE).
    Cpsr = 33,
}

/// ARM64 system registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Aarch64SysReg {
    // Exception handling
    VbarEl1 = 0,
    ElrEl1 = 1,
    EsrEl1 = 2,
    FarEl1 = 3,
    SpsrEl1 = 4,

    // System control
    SctlrEl1 = 5,
    TcrEl1 = 6,
    Ttbr0El1 = 7,
    Ttbr1El1 = 8,
    MairEl1 = 9,

    // Identification
    MidrEl1 = 10,
    MpidrEl1 = 11,

    // Timer
    CntfrqEl0 = 12,
    CntvctEl0 = 13,
    CntvCvalEl0 = 14,
    CntvCtlEl0 = 15,
    CntpCtlEl0 = 16,
    CntpCvalEl0 = 17,

    // Memory
    ParEl1 = 18,

    // Debug
    MdscrEl1 = 19,
}

/// Errors from hypervisor operations.
#[derive(Debug, thiserror::Error)]
pub enum HypervisorError {
    #[error("Failed to create VM: {0}")]
    VmCreate(String),
    #[error("Failed to destroy VM: {0}")]
    VmDestroy(String),
    #[error("Failed to map memory: {0}")]
    MemoryMap(String),
    #[error("Failed to unmap memory: {0}")]
    MemoryUnmap(String),
    #[error("Failed to create vCPU: {0}")]
    VcpuCreate(String),
    #[error("Failed to run vCPU: {0}")]
    VcpuRun(String),
    #[error("Failed to get register: {0}")]
    GetReg(String),
    #[error("Failed to set register: {0}")]
    SetReg(String),
    #[error("Failed to create interrupt controller: {0}")]
    InterruptController(String),
    #[error("Operation not supported: {0}")]
    NotSupported(String),
    #[error("Invalid argument: {0}")]
    InvalidArgument(String),
    #[error("Permission denied: {0}")]
    PermissionDenied(String),
    #[error("Resource busy: {0}")]
    Busy(String),
    #[error("Unknown error: {0}")]
    Unknown(i32),
}

use std::sync::Arc;

// =============================================================================
// Hypervisor Traits
// =============================================================================

/// Trait for virtual machine implementations.
///
/// This trait abstracts over platform-specific VM implementations (KVM, HVF)
/// to provide a common interface for the VMM layer.
pub trait VmTrait: Send + Sync + Sized {
    /// The vCPU type for this VM.
    type Vcpu: VcpuTrait;

    /// Creates a new vCPU for this VM.
    ///
    /// # Arguments
    /// * `index` - The vCPU index (0-based)
    ///
    /// # Note
    /// On HVF, the vCPU is bound to the creating thread.
    fn create_vcpu(self: &Arc<Self>, index: u8) -> Result<Self::Vcpu, HypervisorError>;

    /// Maps a region of host memory into the guest physical address space.
    ///
    /// # Arguments
    /// * `guest_addr` - Guest physical address to map at
    /// * `host_addr` - Pointer to host memory
    /// * `size` - Size of the region in bytes (must be page-aligned)
    /// * `permissions` - Access permissions for the region
    fn map_memory(
        &self,
        guest_addr: u64,
        host_addr: *mut u8,
        size: usize,
        permissions: MemoryPermissions,
    ) -> Result<(), HypervisorError>;

    /// Unmaps a region from the guest physical address space.
    fn unmap_memory(&self, guest_addr: u64, size: usize) -> Result<(), HypervisorError>;
}

/// Trait for vCPU implementations.
///
/// This trait abstracts over platform-specific vCPU implementations.
pub trait VcpuTrait: Send {
    /// Runs the vCPU until an exit condition occurs.
    fn run(&mut self) -> Result<VcpuExit, HypervisorError>;

    /// Gets the value of a general-purpose register.
    fn get_reg(&self, reg: Aarch64Reg) -> Result<u64, HypervisorError>;

    /// Sets the value of a general-purpose register.
    fn set_reg(&mut self, reg: Aarch64Reg, value: u64) -> Result<(), HypervisorError>;

    /// Gets the value of a system register.
    fn get_sys_reg(&self, reg: Aarch64SysReg) -> Result<u64, HypervisorError>;

    /// Sets the value of a system register.
    fn set_sys_reg(&mut self, reg: Aarch64SysReg, value: u64) -> Result<(), HypervisorError>;
}

/// Trait for interrupt controller implementations.
///
/// On Linux/KVM, this is typically the GIC accessed via DeviceFd.
/// On macOS/HVF, this uses direct vCPU interrupt injection.
pub trait InterruptController: Send + Sync {
    /// Sends an interrupt to the guest.
    fn send_irq(&self, irq: u32) -> Result<(), HypervisorError>;

    /// Sets the level of an interrupt line.
    fn set_irq_line(&self, irq: u32, level: bool) -> Result<(), HypervisorError>;
}

#[cfg(target_os = "macos")]
pub use hvf::{HvfGic, HvfVcpu, HvfVm};
