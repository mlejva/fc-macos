// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! HVF Virtual CPU implementation.
//!
//! This module provides the `HvfVcpu` type which manages a virtual CPU
//! using Apple's Hypervisor.framework.

use std::ptr;
use std::sync::Arc;
use std::thread::{self, ThreadId};

use super::sys::{
    self, data_abort_access_size, data_abort_is_write, data_abort_isv, data_abort_srt, esr_ec,
    esr_iss, hv_result, hv_vcpu_exit_t, hv_vcpu_t, EC_DATA_ABORT_LOWER_EL, EC_DATA_ABORT_SAME_EL,
    EC_HVC_AA64, EC_SMC_AA64, EC_WFI_WFE,
};
use super::HvfVm;
use crate::hypervisor::{Aarch64Reg, Aarch64SysReg, HypervisorError, VcpuExit, VcpuTrait};

/// Virtual CPU backed by Apple's Hypervisor.framework.
///
/// # Thread Affinity
///
/// Hypervisor.framework binds each vCPU to the thread that created it.
/// All vCPU operations (get/set registers, run) must be performed on
/// the same thread that called `HvfVm::create_vcpu()`.
///
/// Attempting to use the vCPU from a different thread will result in
/// undefined behavior or errors from the hypervisor.
pub struct HvfVcpu {
    /// The underlying HVF vCPU handle.
    handle: hv_vcpu_t,
    /// Pointer to the exit information structure.
    exit_info: *mut hv_vcpu_exit_t,
    /// The vCPU index.
    index: u8,
    /// Reference to the parent VM.
    _vm: Arc<HvfVm>,
    /// Thread ID that created this vCPU (for affinity checking).
    bound_thread: ThreadId,
}

// SAFETY: HvfVcpu is Send because the vCPU can be sent to another thread,
// but it can only be used on the thread that created it. We enforce this
// at runtime with bound_thread checks.
unsafe impl Send for HvfVcpu {}

impl HvfVcpu {
    /// Creates a new vCPU.
    ///
    /// This function must be called from the thread that will run the vCPU.
    pub(super) fn new(vm: Arc<HvfVm>, index: u8) -> Result<Self, HypervisorError> {
        let mut handle: hv_vcpu_t = 0;
        let mut exit_info: *mut hv_vcpu_exit_t = ptr::null_mut();

        let ret = unsafe { sys::hv_vcpu_create(&mut handle, &mut exit_info, ptr::null_mut()) };
        hv_result(ret).map_err(|e| {
            HypervisorError::VcpuCreate(format!("hv_vcpu_create failed: {:?}", e))
        })?;

        Ok(Self {
            handle,
            exit_info,
            index,
            _vm: vm,
            bound_thread: thread::current().id(),
        })
    }

    /// Returns the vCPU index.
    pub fn index(&self) -> u8 {
        self.index
    }

    /// Returns the thread ID that this vCPU is bound to.
    pub fn bound_thread(&self) -> ThreadId {
        self.bound_thread
    }

    /// Checks if the current thread is the bound thread.
    fn check_thread_affinity(&self) -> Result<(), HypervisorError> {
        if thread::current().id() != self.bound_thread {
            return Err(HypervisorError::InvalidArgument(
                "vCPU operation called from wrong thread. HVF vCPUs are thread-bound.".to_string(),
            ));
        }
        Ok(())
    }

    /// Runs the vCPU until an exit condition occurs.
    ///
    /// # Returns
    ///
    /// Returns a `VcpuExit` describing why the vCPU exited.
    ///
    /// # Thread Safety
    ///
    /// This must be called from the same thread that created the vCPU.
    pub fn run(&mut self) -> Result<VcpuExit, HypervisorError> {
        self.check_thread_affinity()?;

        let ret = unsafe { sys::hv_vcpu_run(self.handle) };
        hv_result(ret).map_err(|e| HypervisorError::VcpuRun(format!("hv_vcpu_run failed: {:?}", e)))?;

        // Parse the exit reason
        let exit = unsafe { &*self.exit_info };
        self.parse_exit(exit)
    }

    /// Parses the exit information into a VcpuExit.
    fn parse_exit(&self, exit: &hv_vcpu_exit_t) -> Result<VcpuExit, HypervisorError> {
        match exit.reason {
            sys::hv_exit_reason_t::HV_EXIT_REASON_CANCELED => {
                // The vCPU was canceled (e.g., by another thread)
                Ok(VcpuExit::Unknown(0))
            }
            sys::hv_exit_reason_t::HV_EXIT_REASON_EXCEPTION => {
                // Parse the exception
                let exception = unsafe { exit.u.exception };
                let syndrome = exception.syndrome;
                let ec = esr_ec(syndrome);
                let iss = esr_iss(syndrome);

                match ec {
                    EC_DATA_ABORT_LOWER_EL | EC_DATA_ABORT_SAME_EL => {
                        // Data abort - likely MMIO
                        self.parse_data_abort(exception.physical_address, iss)
                    }
                    EC_WFI_WFE => {
                        // WFI/WFE instruction - treat as HLT
                        Ok(VcpuExit::Hlt)
                    }
                    EC_HVC_AA64 => {
                        // Hypervisor call - typically PSCI
                        // Return as Exception so caller can handle PSCI calls
                        // The function ID is in X0, immediate is typically 0
                        Ok(VcpuExit::Exception { syndrome })
                    }
                    EC_SMC_AA64 => {
                        // Secure Monitor Call - typically PSCI
                        Ok(VcpuExit::SystemEvent { event_type: 0 })
                    }
                    _ => {
                        // Other exception
                        Ok(VcpuExit::Exception { syndrome })
                    }
                }
            }
            sys::hv_exit_reason_t::HV_EXIT_REASON_VTIMER_ACTIVATED => {
                Ok(VcpuExit::VTimerActivated)
            }
            sys::hv_exit_reason_t::HV_EXIT_REASON_UNKNOWN => {
                Ok(VcpuExit::Unknown(0))
            }
        }
    }

    /// Parses a data abort (MMIO access).
    fn parse_data_abort(&self, fault_addr: u64, iss: u64) -> Result<VcpuExit, HypervisorError> {
        let is_write = data_abort_is_write(iss);
        let access_size = data_abort_access_size(iss);

        if is_write {
            // For writes, we need to get the data from the register
            let data = if data_abort_isv(iss) {
                let srt = data_abort_srt(iss);
                let value = self.get_reg_by_index(srt)?;
                // Truncate to access size
                let bytes: Vec<u8> = match access_size {
                    1 => vec![value as u8],
                    2 => (value as u16).to_le_bytes().to_vec(),
                    4 => (value as u32).to_le_bytes().to_vec(),
                    8 => value.to_le_bytes().to_vec(),
                    _ => vec![0; access_size],
                };
                bytes
            } else {
                // ISV not valid, can't determine the data
                vec![0; access_size]
            };

            Ok(VcpuExit::MmioWrite {
                addr: fault_addr,
                data,
            })
        } else {
            Ok(VcpuExit::MmioRead {
                addr: fault_addr,
                len: access_size,
            })
        }
    }

    /// Gets a general-purpose register value by index (0-30).
    fn get_reg_by_index(&self, index: u32) -> Result<u64, HypervisorError> {
        if index > 30 {
            return Ok(0); // XZR
        }
        let reg = unsafe { std::mem::transmute::<u32, sys::hv_reg_t>(index) };
        let mut value: u64 = 0;
        let ret = unsafe { sys::hv_vcpu_get_reg(self.handle, reg, &mut value) };
        hv_result(ret)?;
        Ok(value)
    }

    /// Gets the value of a general-purpose register.
    pub fn get_reg(&self, reg: Aarch64Reg) -> Result<u64, HypervisorError> {
        self.check_thread_affinity()?;

        let hv_reg = self.map_reg(reg);
        let mut value: u64 = 0;
        let ret = unsafe { sys::hv_vcpu_get_reg(self.handle, hv_reg, &mut value) };
        hv_result(ret).map_err(|e| {
            HypervisorError::GetReg(format!("hv_vcpu_get_reg failed for {:?}: {:?}", reg, e))
        })?;
        Ok(value)
    }

    /// Sets the value of a general-purpose register.
    pub fn set_reg(&mut self, reg: Aarch64Reg, value: u64) -> Result<(), HypervisorError> {
        self.check_thread_affinity()?;

        let hv_reg = self.map_reg(reg);
        let ret = unsafe { sys::hv_vcpu_set_reg(self.handle, hv_reg, value) };
        hv_result(ret).map_err(|e| {
            HypervisorError::SetReg(format!("hv_vcpu_set_reg failed for {:?}: {:?}", reg, e))
        })
    }

    /// Gets the value of a system register.
    pub fn get_sys_reg(&self, reg: Aarch64SysReg) -> Result<u64, HypervisorError> {
        self.check_thread_affinity()?;

        let hv_reg = self.map_sys_reg(reg)?;
        let mut value: u64 = 0;
        let ret = unsafe { sys::hv_vcpu_get_sys_reg(self.handle, hv_reg, &mut value) };
        hv_result(ret).map_err(|e| {
            HypervisorError::GetReg(format!("hv_vcpu_get_sys_reg failed for {:?}: {:?}", reg, e))
        })?;
        Ok(value)
    }

    /// Sets the value of a system register.
    pub fn set_sys_reg(&mut self, reg: Aarch64SysReg, value: u64) -> Result<(), HypervisorError> {
        self.check_thread_affinity()?;

        let hv_reg = self.map_sys_reg(reg)?;
        let ret = unsafe { sys::hv_vcpu_set_sys_reg(self.handle, hv_reg, value) };
        hv_result(ret).map_err(|e| {
            HypervisorError::SetReg(format!("hv_vcpu_set_sys_reg failed for {:?}: {:?}", reg, e))
        })
    }

    /// Maps our register enum to HVF's register enum.
    fn map_reg(&self, reg: Aarch64Reg) -> sys::hv_reg_t {
        match reg {
            Aarch64Reg::X0 => sys::hv_reg_t::HV_REG_X0,
            Aarch64Reg::X1 => sys::hv_reg_t::HV_REG_X1,
            Aarch64Reg::X2 => sys::hv_reg_t::HV_REG_X2,
            Aarch64Reg::X3 => sys::hv_reg_t::HV_REG_X3,
            Aarch64Reg::X4 => sys::hv_reg_t::HV_REG_X4,
            Aarch64Reg::X5 => sys::hv_reg_t::HV_REG_X5,
            Aarch64Reg::X6 => sys::hv_reg_t::HV_REG_X6,
            Aarch64Reg::X7 => sys::hv_reg_t::HV_REG_X7,
            Aarch64Reg::X8 => sys::hv_reg_t::HV_REG_X8,
            Aarch64Reg::X9 => sys::hv_reg_t::HV_REG_X9,
            Aarch64Reg::X10 => sys::hv_reg_t::HV_REG_X10,
            Aarch64Reg::X11 => sys::hv_reg_t::HV_REG_X11,
            Aarch64Reg::X12 => sys::hv_reg_t::HV_REG_X12,
            Aarch64Reg::X13 => sys::hv_reg_t::HV_REG_X13,
            Aarch64Reg::X14 => sys::hv_reg_t::HV_REG_X14,
            Aarch64Reg::X15 => sys::hv_reg_t::HV_REG_X15,
            Aarch64Reg::X16 => sys::hv_reg_t::HV_REG_X16,
            Aarch64Reg::X17 => sys::hv_reg_t::HV_REG_X17,
            Aarch64Reg::X18 => sys::hv_reg_t::HV_REG_X18,
            Aarch64Reg::X19 => sys::hv_reg_t::HV_REG_X19,
            Aarch64Reg::X20 => sys::hv_reg_t::HV_REG_X20,
            Aarch64Reg::X21 => sys::hv_reg_t::HV_REG_X21,
            Aarch64Reg::X22 => sys::hv_reg_t::HV_REG_X22,
            Aarch64Reg::X23 => sys::hv_reg_t::HV_REG_X23,
            Aarch64Reg::X24 => sys::hv_reg_t::HV_REG_X24,
            Aarch64Reg::X25 => sys::hv_reg_t::HV_REG_X25,
            Aarch64Reg::X26 => sys::hv_reg_t::HV_REG_X26,
            Aarch64Reg::X27 => sys::hv_reg_t::HV_REG_X27,
            Aarch64Reg::X28 => sys::hv_reg_t::HV_REG_X28,
            Aarch64Reg::Fp => sys::hv_reg_t::HV_REG_FP,
            Aarch64Reg::Lr => sys::hv_reg_t::HV_REG_LR,
            Aarch64Reg::Pc => sys::hv_reg_t::HV_REG_PC,
            Aarch64Reg::Sp => sys::hv_reg_t::HV_REG_X28, // SP is accessed via sys reg
            Aarch64Reg::Cpsr => sys::hv_reg_t::HV_REG_CPSR,
        }
    }

    /// Maps our system register enum to HVF's system register enum.
    fn map_sys_reg(&self, reg: Aarch64SysReg) -> Result<sys::hv_sys_reg_t, HypervisorError> {
        let hv_reg = match reg {
            Aarch64SysReg::VbarEl1 => sys::hv_sys_reg_t::HV_SYS_REG_VBAR_EL1,
            Aarch64SysReg::ElrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_ELR_EL1,
            Aarch64SysReg::EsrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_ESR_EL1,
            Aarch64SysReg::FarEl1 => sys::hv_sys_reg_t::HV_SYS_REG_FAR_EL1,
            Aarch64SysReg::SpsrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_SPSR_EL1,
            Aarch64SysReg::SctlrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_SCTLR_EL1,
            Aarch64SysReg::TcrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_TCR_EL1,
            Aarch64SysReg::Ttbr0El1 => sys::hv_sys_reg_t::HV_SYS_REG_TTBR0_EL1,
            Aarch64SysReg::Ttbr1El1 => sys::hv_sys_reg_t::HV_SYS_REG_TTBR1_EL1,
            Aarch64SysReg::MairEl1 => sys::hv_sys_reg_t::HV_SYS_REG_MAIR_EL1,
            Aarch64SysReg::MidrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_MIDR_EL1,
            Aarch64SysReg::MpidrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_MPIDR_EL1,
            Aarch64SysReg::CntvCtlEl0 => sys::hv_sys_reg_t::HV_SYS_REG_CNTV_CTL_EL0,
            Aarch64SysReg::CntvCvalEl0 => sys::hv_sys_reg_t::HV_SYS_REG_CNTV_CVAL_EL0,
            Aarch64SysReg::ParEl1 => sys::hv_sys_reg_t::HV_SYS_REG_PAR_EL1,
            Aarch64SysReg::MdscrEl1 => sys::hv_sys_reg_t::HV_SYS_REG_MDSCR_EL1,
            _ => {
                return Err(HypervisorError::NotSupported(format!(
                    "System register {:?} not mapped",
                    reg
                )))
            }
        };
        Ok(hv_reg)
    }

    /// Sets the virtual timer mask.
    ///
    /// When masked, the virtual timer will not generate exits.
    pub fn set_vtimer_mask(&mut self, masked: bool) -> Result<(), HypervisorError> {
        self.check_thread_affinity()?;

        let ret = unsafe { sys::hv_vcpu_set_vtimer_mask(self.handle, masked) };
        hv_result(ret).map_err(|e| {
            HypervisorError::SetReg(format!("hv_vcpu_set_vtimer_mask failed: {:?}", e))
        })
    }

    /// Gets the virtual timer mask.
    pub fn get_vtimer_mask(&self) -> Result<bool, HypervisorError> {
        self.check_thread_affinity()?;

        let mut masked = false;
        let ret = unsafe { sys::hv_vcpu_get_vtimer_mask(self.handle, &mut masked) };
        hv_result(ret)?;
        Ok(masked)
    }

    /// Advances the PC past the current instruction.
    ///
    /// This is typically called after handling an MMIO exit to resume
    /// execution at the next instruction.
    pub fn advance_pc(&mut self, instruction_len: u64) -> Result<(), HypervisorError> {
        let pc = self.get_reg(Aarch64Reg::Pc)?;
        self.set_reg(Aarch64Reg::Pc, pc + instruction_len)
    }

    /// Completes an MMIO read by writing the result to the destination register.
    ///
    /// # Arguments
    ///
    /// * `data` - The data read from the MMIO region
    ///
    /// This must be called after handling an `MmioRead` exit before
    /// resuming execution.
    pub fn complete_mmio_read(&mut self, data: &[u8]) -> Result<(), HypervisorError> {
        // Get the syndrome to find the destination register
        let exit = unsafe { &*self.exit_info };
        let exception = unsafe { exit.u.exception };
        let iss = esr_iss(exception.syndrome);

        if !data_abort_isv(iss) {
            // Can't determine destination register
            return Ok(());
        }

        let srt = data_abort_srt(iss);
        if srt == 31 {
            // XZR - discard the result
            return Ok(());
        }

        // Convert data to u64
        let value = match data.len() {
            1 => data[0] as u64,
            2 => u16::from_le_bytes([data[0], data[1]]) as u64,
            4 => u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as u64,
            8 => u64::from_le_bytes([
                data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
            ]),
            _ => return Err(HypervisorError::InvalidArgument("Invalid data size".to_string())),
        };

        // Write to the destination register
        let reg = unsafe { std::mem::transmute::<u32, sys::hv_reg_t>(srt) };
        let ret = unsafe { sys::hv_vcpu_set_reg(self.handle, reg, value) };
        hv_result(ret)?;

        // Advance PC past the faulting instruction (4 bytes for AArch64)
        self.advance_pc(4)
    }

    /// Completes an MMIO write by advancing past the instruction.
    ///
    /// This must be called after handling an `MmioWrite` exit before
    /// resuming execution.
    pub fn complete_mmio_write(&mut self) -> Result<(), HypervisorError> {
        // Just advance PC past the faulting instruction
        self.advance_pc(4)
    }

    /// Sets a pending IRQ for this vCPU.
    ///
    /// The IRQ will be delivered when the vCPU next runs and interrupts
    /// are enabled.
    pub fn set_pending_irq(&mut self, pending: bool) -> Result<(), HypervisorError> {
        self.check_thread_affinity()?;
        let ret = unsafe {
            sys::hv_vcpu_set_pending_interrupt(
                self.handle,
                sys::HV_INTERRUPT_TYPE_IRQ,
                pending,
            )
        };
        hv_result(ret).map_err(|e| HypervisorError::SetReg(format!("set_pending_irq failed: {:?}", e)))
    }

    /// Gets whether an IRQ is pending for this vCPU.
    pub fn get_pending_irq(&self) -> Result<bool, HypervisorError> {
        self.check_thread_affinity()?;
        let mut pending = false;
        let ret = unsafe {
            sys::hv_vcpu_get_pending_interrupt(
                self.handle,
                sys::HV_INTERRUPT_TYPE_IRQ,
                &mut pending,
            )
        };
        hv_result(ret).map_err(|e| HypervisorError::GetReg(format!("get_pending_irq failed: {:?}", e)))?;
        Ok(pending)
    }
}

// Implement VcpuTrait for HvfVcpu
impl VcpuTrait for HvfVcpu {
    fn run(&mut self) -> Result<VcpuExit, HypervisorError> {
        HvfVcpu::run(self)
    }

    fn get_reg(&self, reg: Aarch64Reg) -> Result<u64, HypervisorError> {
        HvfVcpu::get_reg(self, reg)
    }

    fn set_reg(&mut self, reg: Aarch64Reg, value: u64) -> Result<(), HypervisorError> {
        HvfVcpu::set_reg(self, reg, value)
    }

    fn get_sys_reg(&self, reg: Aarch64SysReg) -> Result<u64, HypervisorError> {
        HvfVcpu::get_sys_reg(self, reg)
    }

    fn set_sys_reg(&mut self, reg: Aarch64SysReg, value: u64) -> Result<(), HypervisorError> {
        HvfVcpu::set_sys_reg(self, reg, value)
    }
}

impl Drop for HvfVcpu {
    fn drop(&mut self) {
        // Note: hv_vcpu_destroy must be called from the thread that created the vCPU
        // If we're on a different thread, we can't destroy it properly.
        // This is a limitation of HVF's design.
        if thread::current().id() == self.bound_thread {
            let ret = unsafe { sys::hv_vcpu_destroy(self.handle) };
            if ret != sys::HV_SUCCESS {
                log::error!("hv_vcpu_destroy failed: {}", ret);
            }
        } else {
            log::error!(
                "vCPU {} dropped from wrong thread. Cannot destroy properly.",
                self.index
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_vcpu_create() {
        let vm = HvfVm::new().expect("Failed to create VM");
        let vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");
        assert_eq!(vcpu.index(), 0);
        assert_eq!(vcpu.bound_thread(), thread::current().id());
    }

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_vcpu_registers() {
        let vm = HvfVm::new().expect("Failed to create VM");
        let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

        // Test setting and getting X0
        vcpu.set_reg(Aarch64Reg::X0, 0x12345678).unwrap();
        assert_eq!(vcpu.get_reg(Aarch64Reg::X0).unwrap(), 0x12345678);

        // Test setting and getting PC
        vcpu.set_reg(Aarch64Reg::Pc, 0x80000000).unwrap();
        assert_eq!(vcpu.get_reg(Aarch64Reg::Pc).unwrap(), 0x80000000);

        // Test CPSR (PSTATE)
        vcpu.set_reg(Aarch64Reg::Cpsr, 0x3C5).unwrap();
        assert_eq!(vcpu.get_reg(Aarch64Reg::Cpsr).unwrap(), 0x3C5);
    }

    #[test]
    #[ignore = "Requires hypervisor entitlement"]
    fn test_vcpu_sys_registers() {
        let vm = HvfVm::new().expect("Failed to create VM");
        let mut vcpu = vm.create_vcpu(0).expect("Failed to create vCPU");

        // Test VBAR_EL1
        vcpu.set_sys_reg(Aarch64SysReg::VbarEl1, 0x40000000).unwrap();
        assert_eq!(vcpu.get_sys_reg(Aarch64SysReg::VbarEl1).unwrap(), 0x40000000);
    }
}
