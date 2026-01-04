// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! Raw FFI bindings to Apple's Hypervisor.framework for ARM64.
//!
//! These bindings are based on Apple's Hypervisor framework documentation:
//! https://developer.apple.com/documentation/hypervisor

#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]
#![allow(dead_code)]

use std::os::raw::{c_int, c_uint, c_void};

// =============================================================================
// Basic Types
// =============================================================================

/// Return type for Hypervisor.framework functions.
pub type hv_return_t = c_int;

/// VM configuration handle.
pub type hv_vm_config_t = *mut c_void;

/// vCPU instance handle.
pub type hv_vcpu_t = u64;

/// vCPU configuration handle.
pub type hv_vcpu_config_t = *mut c_void;

/// GIC (interrupt controller) handle.
pub type hv_gic_t = *mut c_void;

/// GIC configuration handle.
pub type hv_gic_config_t = *mut c_void;

// =============================================================================
// Error Codes
// =============================================================================

pub const HV_SUCCESS: hv_return_t = 0;
pub const HV_ERROR: hv_return_t = 0xfae94001u32 as i32;
pub const HV_BUSY: hv_return_t = 0xfae94002u32 as i32;
pub const HV_BAD_ARGUMENT: hv_return_t = 0xfae94003u32 as i32;
pub const HV_NO_RESOURCES: hv_return_t = 0xfae94005u32 as i32;
pub const HV_NO_DEVICE: hv_return_t = 0xfae94006u32 as i32;
pub const HV_DENIED: hv_return_t = 0xfae94007u32 as i32;
pub const HV_UNSUPPORTED: hv_return_t = 0xfae9400fu32 as i32;

// =============================================================================
// Memory Permissions
// =============================================================================

pub type hv_memory_flags_t = u64;

pub const HV_MEMORY_READ: hv_memory_flags_t = 1 << 0;
pub const HV_MEMORY_WRITE: hv_memory_flags_t = 1 << 1;
pub const HV_MEMORY_EXEC: hv_memory_flags_t = 1 << 2;

// =============================================================================
// Interrupt Types
// =============================================================================

/// Interrupt type for hv_vcpu_set_pending_interrupt
pub type hv_interrupt_type_t = std::os::raw::c_uint;

/// External IRQ (mapped to ARM IRQ line)
pub const HV_INTERRUPT_TYPE_IRQ: hv_interrupt_type_t = 0;

/// Fast interrupt (mapped to ARM FIQ line)
pub const HV_INTERRUPT_TYPE_FIQ: hv_interrupt_type_t = 1;

// =============================================================================
// vCPU Exit Reasons
// =============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum hv_exit_reason_t {
    HV_EXIT_REASON_CANCELED = 0,
    HV_EXIT_REASON_EXCEPTION = 1,
    HV_EXIT_REASON_VTIMER_ACTIVATED = 2,
    HV_EXIT_REASON_UNKNOWN = 3,
}

// =============================================================================
// vCPU Exit Information
// =============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct hv_vcpu_exit_exception_t {
    pub syndrome: u64,
    pub virtual_address: u64,
    pub physical_address: u64,
}

#[repr(C)]
pub union hv_vcpu_exit_u {
    pub exception: hv_vcpu_exit_exception_t,
    pub padding: [u8; 256],
}

#[repr(C)]
pub struct hv_vcpu_exit_t {
    pub reason: hv_exit_reason_t,
    pub u: hv_vcpu_exit_u,
}

// =============================================================================
// ARM64 Registers
// =============================================================================

/// ARM64 general-purpose registers for hv_vcpu_get_reg/hv_vcpu_set_reg.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum hv_reg_t {
    HV_REG_X0 = 0,
    HV_REG_X1 = 1,
    HV_REG_X2 = 2,
    HV_REG_X3 = 3,
    HV_REG_X4 = 4,
    HV_REG_X5 = 5,
    HV_REG_X6 = 6,
    HV_REG_X7 = 7,
    HV_REG_X8 = 8,
    HV_REG_X9 = 9,
    HV_REG_X10 = 10,
    HV_REG_X11 = 11,
    HV_REG_X12 = 12,
    HV_REG_X13 = 13,
    HV_REG_X14 = 14,
    HV_REG_X15 = 15,
    HV_REG_X16 = 16,
    HV_REG_X17 = 17,
    HV_REG_X18 = 18,
    HV_REG_X19 = 19,
    HV_REG_X20 = 20,
    HV_REG_X21 = 21,
    HV_REG_X22 = 22,
    HV_REG_X23 = 23,
    HV_REG_X24 = 24,
    HV_REG_X25 = 25,
    HV_REG_X26 = 26,
    HV_REG_X27 = 27,
    HV_REG_X28 = 28,
    HV_REG_FP = 29,
    HV_REG_LR = 30,
    HV_REG_PC = 31,
    HV_REG_FPCR = 32,
    HV_REG_FPSR = 33,
    HV_REG_CPSR = 34,
}

/// ARM64 system registers for hv_vcpu_get_sys_reg/hv_vcpu_set_sys_reg.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum hv_sys_reg_t {
    // Identification registers
    HV_SYS_REG_DBGBVR0_EL1 = 0x8004,
    HV_SYS_REG_DBGBCR0_EL1 = 0x8005,
    HV_SYS_REG_DBGWVR0_EL1 = 0x8006,
    HV_SYS_REG_DBGWCR0_EL1 = 0x8007,

    HV_SYS_REG_MDCCINT_EL1 = 0x8010,
    HV_SYS_REG_MDSCR_EL1 = 0x8012,

    HV_SYS_REG_MIDR_EL1 = 0xC000,
    HV_SYS_REG_MPIDR_EL1 = 0xC005,

    // System control registers
    HV_SYS_REG_ID_AA64PFR0_EL1 = 0xC020,
    HV_SYS_REG_ID_AA64PFR1_EL1 = 0xC021,
    HV_SYS_REG_ID_AA64DFR0_EL1 = 0xC028,
    HV_SYS_REG_ID_AA64DFR1_EL1 = 0xC029,
    HV_SYS_REG_ID_AA64ISAR0_EL1 = 0xC030,
    HV_SYS_REG_ID_AA64ISAR1_EL1 = 0xC031,
    HV_SYS_REG_ID_AA64MMFR0_EL1 = 0xC038,
    HV_SYS_REG_ID_AA64MMFR1_EL1 = 0xC039,
    HV_SYS_REG_ID_AA64MMFR2_EL1 = 0xC03A,

    HV_SYS_REG_SCTLR_EL1 = 0xC080,
    HV_SYS_REG_CPACR_EL1 = 0xC082,

    HV_SYS_REG_TTBR0_EL1 = 0xC100,
    HV_SYS_REG_TTBR1_EL1 = 0xC101,
    HV_SYS_REG_TCR_EL1 = 0xC102,

    // Exception handling registers
    HV_SYS_REG_AFSR0_EL1 = 0xC288,
    HV_SYS_REG_AFSR1_EL1 = 0xC289,
    HV_SYS_REG_ESR_EL1 = 0xC290,
    HV_SYS_REG_FAR_EL1 = 0xC300,
    HV_SYS_REG_PAR_EL1 = 0xC3A0,

    HV_SYS_REG_MAIR_EL1 = 0xC510,
    HV_SYS_REG_AMAIR_EL1 = 0xC518,

    HV_SYS_REG_VBAR_EL1 = 0xC600,

    HV_SYS_REG_CONTEXTIDR_EL1 = 0xC681,
    HV_SYS_REG_TPIDR_EL1 = 0xC684,
    HV_SYS_REG_TPIDR_EL0 = 0xDE82,
    HV_SYS_REG_TPIDRRO_EL0 = 0xDE83,

    // Timer registers
    HV_SYS_REG_CNTV_CTL_EL0 = 0xDF19,
    HV_SYS_REG_CNTV_CVAL_EL0 = 0xDF1A,

    HV_SYS_REG_SP_EL0 = 0xE208,
    HV_SYS_REG_SP_EL1 = 0xE308,

    HV_SYS_REG_ELR_EL1 = 0xE201,
    HV_SYS_REG_SPSR_EL1 = 0xE200,
}

// =============================================================================
// ARM64 Exception Classes (EC field from ESR_EL1/ESR_EL2)
// =============================================================================

pub const EC_UNKNOWN: u64 = 0x00;
pub const EC_WFI_WFE: u64 = 0x01;
pub const EC_CP15_MCR_MRC: u64 = 0x03;
pub const EC_CP15_MCRR_MRRC: u64 = 0x04;
pub const EC_CP14_MCR_MRC: u64 = 0x05;
pub const EC_CP14_LDC_STC: u64 = 0x06;
pub const EC_SVE_SIMD_FP: u64 = 0x07;
pub const EC_CP10_ID: u64 = 0x08;
pub const EC_PAC: u64 = 0x09;
pub const EC_CP14_MRRC: u64 = 0x0C;
pub const EC_BRANCH_TARGET: u64 = 0x0D;
pub const EC_ILLEGAL_EXECUTION: u64 = 0x0E;
pub const EC_SVC_AA32: u64 = 0x11;
pub const EC_HVC_AA32: u64 = 0x12;
pub const EC_SMC_AA32: u64 = 0x13;
pub const EC_SVC_AA64: u64 = 0x15;
pub const EC_HVC_AA64: u64 = 0x16;
pub const EC_SMC_AA64: u64 = 0x17;
pub const EC_SYS_REG: u64 = 0x18;
pub const EC_SVE: u64 = 0x19;
pub const EC_INST_ABORT_LOWER_EL: u64 = 0x20;
pub const EC_INST_ABORT_SAME_EL: u64 = 0x21;
pub const EC_PC_ALIGNMENT: u64 = 0x22;
pub const EC_DATA_ABORT_LOWER_EL: u64 = 0x24;
pub const EC_DATA_ABORT_SAME_EL: u64 = 0x25;
pub const EC_SP_ALIGNMENT: u64 = 0x26;
pub const EC_FP_AA32: u64 = 0x28;
pub const EC_FP_AA64: u64 = 0x2C;
pub const EC_SERROR: u64 = 0x2F;
pub const EC_BREAKPOINT_LOWER_EL: u64 = 0x30;
pub const EC_BREAKPOINT_SAME_EL: u64 = 0x31;
pub const EC_SOFTWARE_STEP_LOWER_EL: u64 = 0x32;
pub const EC_SOFTWARE_STEP_SAME_EL: u64 = 0x33;
pub const EC_WATCHPOINT_LOWER_EL: u64 = 0x34;
pub const EC_WATCHPOINT_SAME_EL: u64 = 0x35;
pub const EC_BKPT_AA32: u64 = 0x38;
pub const EC_VECTOR_CATCH_AA32: u64 = 0x3A;
pub const EC_BRK_AA64: u64 = 0x3C;

// Extract the Exception Class from ESR
#[inline]
pub fn esr_ec(esr: u64) -> u64 {
    (esr >> 26) & 0x3F
}

// Extract the Instruction Specific Syndrome from ESR
#[inline]
pub fn esr_iss(esr: u64) -> u64 {
    esr & 0x1FFFFFF
}

// For data aborts: check if it's a write (WnR bit)
#[inline]
pub fn data_abort_is_write(iss: u64) -> bool {
    (iss & (1 << 6)) != 0
}

// For data aborts: get the access size (SAS field)
#[inline]
pub fn data_abort_access_size(iss: u64) -> usize {
    1 << ((iss >> 22) & 0x3)
}

// For data aborts: check if syndrome is valid (ISV bit)
#[inline]
pub fn data_abort_isv(iss: u64) -> bool {
    (iss & (1 << 24)) != 0
}

// For data aborts: get the register number (SRT field)
#[inline]
pub fn data_abort_srt(iss: u64) -> u32 {
    ((iss >> 16) & 0x1F) as u32
}

// =============================================================================
// GIC (Generic Interrupt Controller) Types
// =============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum hv_gic_distributor_reg_t {
    HV_GIC_DISTRIBUTOR_REG_IGROUPR0 = 0,
    // Add more as needed
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum hv_gic_redistributor_reg_t {
    HV_GIC_REDISTRIBUTOR_REG_IGROUPR0 = 0,
    // Add more as needed
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum hv_gic_icc_reg_t {
    HV_GIC_ICC_REG_AP0R0_EL1 = 0,
    HV_GIC_ICC_REG_AP0R1_EL1 = 1,
    HV_GIC_ICC_REG_AP0R2_EL1 = 2,
    HV_GIC_ICC_REG_AP0R3_EL1 = 3,
    HV_GIC_ICC_REG_AP1R0_EL1 = 4,
    HV_GIC_ICC_REG_AP1R1_EL1 = 5,
    HV_GIC_ICC_REG_AP1R2_EL1 = 6,
    HV_GIC_ICC_REG_AP1R3_EL1 = 7,
    HV_GIC_ICC_REG_BPR0_EL1 = 8,
    HV_GIC_ICC_REG_BPR1_EL1 = 9,
    HV_GIC_ICC_REG_CTLR_EL1 = 10,
    HV_GIC_ICC_REG_IGRPEN0_EL1 = 11,
    HV_GIC_ICC_REG_IGRPEN1_EL1 = 12,
    HV_GIC_ICC_REG_PMR_EL1 = 13,
    HV_GIC_ICC_REG_RPR_EL1 = 14,
    HV_GIC_ICC_REG_SRE_EL1 = 15,
}

// =============================================================================
// FFI Function Declarations
// =============================================================================

#[link(name = "Hypervisor", kind = "framework")]
unsafe extern "C" {
    // =========================================================================
    // VM Management
    // =========================================================================

    /// Creates a VM instance for the current Mach task.
    pub fn hv_vm_create(config: hv_vm_config_t) -> hv_return_t;

    /// Destroys the VM instance associated with the current Mach task.
    pub fn hv_vm_destroy() -> hv_return_t;

    /// Maps memory into the guest physical address space.
    pub fn hv_vm_map(
        addr: *mut c_void,
        ipa: u64,
        size: usize,
        flags: hv_memory_flags_t,
    ) -> hv_return_t;

    /// Unmaps memory from the guest physical address space.
    pub fn hv_vm_unmap(ipa: u64, size: usize) -> hv_return_t;

    /// Protects memory in the guest physical address space.
    pub fn hv_vm_protect(ipa: u64, size: usize, flags: hv_memory_flags_t) -> hv_return_t;

    // =========================================================================
    // vCPU Management
    // =========================================================================

    /// Creates a vCPU instance for the current thread.
    pub fn hv_vcpu_create(
        vcpu: *mut hv_vcpu_t,
        exit: *mut *mut hv_vcpu_exit_t,
        config: hv_vcpu_config_t,
    ) -> hv_return_t;

    /// Destroys a vCPU instance.
    pub fn hv_vcpu_destroy(vcpu: hv_vcpu_t) -> hv_return_t;

    /// Executes a vCPU until it exits back to the host.
    pub fn hv_vcpu_run(vcpu: hv_vcpu_t) -> hv_return_t;

    /// Gets the value of a vCPU general-purpose register.
    pub fn hv_vcpu_get_reg(vcpu: hv_vcpu_t, reg: hv_reg_t, value: *mut u64) -> hv_return_t;

    /// Sets the value of a vCPU general-purpose register.
    pub fn hv_vcpu_set_reg(vcpu: hv_vcpu_t, reg: hv_reg_t, value: u64) -> hv_return_t;

    /// Gets the value of a vCPU system register.
    pub fn hv_vcpu_get_sys_reg(vcpu: hv_vcpu_t, reg: hv_sys_reg_t, value: *mut u64) -> hv_return_t;

    /// Sets the value of a vCPU system register.
    pub fn hv_vcpu_set_sys_reg(vcpu: hv_vcpu_t, reg: hv_sys_reg_t, value: u64) -> hv_return_t;

    /// Gets the pending interrupts for a vCPU.
    pub fn hv_vcpu_get_pending_interrupt(
        vcpu: hv_vcpu_t,
        interrupt_type: c_uint,
        pending: *mut bool,
    ) -> hv_return_t;

    /// Sets a pending interrupt for a vCPU.
    pub fn hv_vcpu_set_pending_interrupt(
        vcpu: hv_vcpu_t,
        interrupt_type: c_uint,
        pending: bool,
    ) -> hv_return_t;

    /// Gets the virtual timer mask for a vCPU.
    pub fn hv_vcpu_get_vtimer_mask(vcpu: hv_vcpu_t, masked: *mut bool) -> hv_return_t;

    /// Sets the virtual timer mask for a vCPU.
    pub fn hv_vcpu_set_vtimer_mask(vcpu: hv_vcpu_t, masked: bool) -> hv_return_t;

    /// Gets the virtual timer offset for a vCPU.
    pub fn hv_vcpu_get_vtimer_offset(vcpu: hv_vcpu_t, offset: *mut u64) -> hv_return_t;

    /// Sets the virtual timer offset for a vCPU.
    pub fn hv_vcpu_set_vtimer_offset(vcpu: hv_vcpu_t, offset: u64) -> hv_return_t;

    // =========================================================================
    // GIC (Generic Interrupt Controller)
    // =========================================================================

    /// Creates a GIC instance.
    pub fn hv_gic_create(config: hv_gic_config_t) -> hv_return_t;

    /// Destroys the GIC instance.
    pub fn hv_gic_destroy() -> hv_return_t;

    /// Gets a GIC distributor register.
    pub fn hv_gic_get_distributor_reg(
        reg: hv_gic_distributor_reg_t,
        value: *mut u64,
    ) -> hv_return_t;

    /// Sets a GIC distributor register.
    pub fn hv_gic_set_distributor_reg(reg: hv_gic_distributor_reg_t, value: u64) -> hv_return_t;

    /// Gets a GIC redistributor register.
    pub fn hv_gic_get_redistributor_reg(
        vcpu: hv_vcpu_t,
        reg: hv_gic_redistributor_reg_t,
        value: *mut u64,
    ) -> hv_return_t;

    /// Sets a GIC redistributor register.
    pub fn hv_gic_set_redistributor_reg(
        vcpu: hv_vcpu_t,
        reg: hv_gic_redistributor_reg_t,
        value: u64,
    ) -> hv_return_t;

    /// Gets a GIC ICC register.
    pub fn hv_gic_get_icc_reg(
        vcpu: hv_vcpu_t,
        reg: hv_gic_icc_reg_t,
        value: *mut u64,
    ) -> hv_return_t;

    /// Sets a GIC ICC register.
    pub fn hv_gic_set_icc_reg(vcpu: hv_vcpu_t, reg: hv_gic_icc_reg_t, value: u64) -> hv_return_t;

    /// Sends an interrupt to the GIC.
    pub fn hv_gic_send_spi(intid: u32) -> hv_return_t;

    /// Sets the state of an interrupt in the GIC.
    pub fn hv_gic_set_spi_state(intid: u32, state: c_uint) -> hv_return_t;

    /// Gets the state of an interrupt in the GIC.
    pub fn hv_gic_get_spi_state(intid: u32, state: *mut c_uint) -> hv_return_t;
}

// =============================================================================
// Helper Functions
// =============================================================================

/// Returns true if the return value indicates success.
pub fn hv_result_is_success(result: hv_return_t) -> bool {
    result == HV_SUCCESS
}

/// Convert an HV return code to a Result.
pub fn hv_result(ret: hv_return_t) -> Result<(), crate::hypervisor::HypervisorError> {
    if ret == HV_SUCCESS {
        Ok(())
    } else {
        Err(hv_error_to_hypervisor_error(ret))
    }
}

/// Convert an HV error code to a HypervisorError.
pub fn hv_error_to_hypervisor_error(ret: hv_return_t) -> crate::hypervisor::HypervisorError {
    use crate::hypervisor::HypervisorError;

    match ret {
        HV_ERROR => HypervisorError::Unknown(ret),
        HV_BUSY => HypervisorError::Busy("Resource is busy".to_string()),
        HV_BAD_ARGUMENT => HypervisorError::InvalidArgument("Bad argument".to_string()),
        HV_NO_RESOURCES => HypervisorError::Unknown(ret),
        HV_NO_DEVICE => HypervisorError::NotSupported("No device available".to_string()),
        HV_DENIED => HypervisorError::PermissionDenied(
            "Permission denied. Ensure com.apple.security.hypervisor entitlement is set."
                .to_string(),
        ),
        HV_UNSUPPORTED => HypervisorError::NotSupported("Operation not supported".to_string()),
        _ => HypervisorError::Unknown(ret),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_esr_parsing() {
        // Data abort from EL0, write, 4 bytes
        let esr: u64 = (EC_DATA_ABORT_LOWER_EL << 26) | (1 << 24) | (2 << 22) | (1 << 6);
        assert_eq!(esr_ec(esr), EC_DATA_ABORT_LOWER_EL);
        assert!(data_abort_isv(esr_iss(esr)));
        assert!(data_abort_is_write(esr_iss(esr)));
        assert_eq!(data_abort_access_size(esr_iss(esr)), 4);
    }

    #[test]
    fn test_memory_flags() {
        assert_eq!(HV_MEMORY_READ, 1);
        assert_eq!(HV_MEMORY_WRITE, 2);
        assert_eq!(HV_MEMORY_EXEC, 4);
        assert_eq!(HV_MEMORY_READ | HV_MEMORY_WRITE | HV_MEMORY_EXEC, 7);
    }
}
