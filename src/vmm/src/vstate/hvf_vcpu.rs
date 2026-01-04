// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! HVF-based Virtual CPU implementation for macOS.
//!
//! This module provides a vCPU wrapper that handles the run loop and
//! MMIO exit processing for HVF-based VMs.

use std::sync::Arc;

use crate::hypervisor::hvf::HvfVcpu;
use crate::hypervisor::{Aarch64Reg, Aarch64SysReg, HypervisorError, VcpuExit};
use crate::vstate::bus::Bus;

/// Action to take after handling a vCPU exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcpuAction {
    /// Continue running the vCPU.
    Continue,
    /// Pause the vCPU (e.g., after HLT).
    Pause,
    /// Shutdown the VM.
    Shutdown,
}

/// Error type for vCPU operations.
#[derive(Debug, thiserror::Error)]
pub enum HvfVcpuError {
    /// Hypervisor error.
    #[error("Hypervisor error: {0}")]
    Hypervisor(#[from] HypervisorError),
    /// MMIO error.
    #[error("MMIO error: {0}")]
    Mmio(String),
    /// Unhandled exit.
    #[error("Unhandled exit: {0}")]
    UnhandledExit(String),
}

/// Virtual CPU using Apple's Hypervisor.framework.
pub struct HvfVcpuWrapper {
    /// The underlying HVF vCPU.
    inner: HvfVcpu,
    /// Reference to the MMIO bus for device emulation.
    mmio_bus: Arc<Bus>,
}

impl HvfVcpuWrapper {
    /// Creates a new vCPU wrapper.
    pub fn new(inner: HvfVcpu, mmio_bus: Arc<Bus>) -> Self {
        Self { inner, mmio_bus }
    }

    /// Returns the vCPU index.
    pub fn index(&self) -> u8 {
        self.inner.index()
    }

    /// Runs the vCPU until an exit condition occurs and handles the exit.
    ///
    /// Returns the action to take after handling the exit.
    pub fn run(&mut self) -> Result<VcpuAction, HvfVcpuError> {
        let exit = self.inner.run()?;
        self.handle_exit(exit)
    }

    /// Handles a vCPU exit.
    fn handle_exit(&mut self, exit: VcpuExit) -> Result<VcpuAction, HvfVcpuError> {
        match exit {
            VcpuExit::MmioRead { addr, len } => {
                self.handle_mmio_read(addr, len)?;
                Ok(VcpuAction::Continue)
            }
            VcpuExit::MmioWrite { addr, data } => {
                self.handle_mmio_write(addr, &data)?;
                Ok(VcpuAction::Continue)
            }
            VcpuExit::Hlt => {
                // WFI/WFE - the guest is waiting for an interrupt
                Ok(VcpuAction::Pause)
            }
            VcpuExit::Shutdown => {
                Ok(VcpuAction::Shutdown)
            }
            VcpuExit::SystemEvent { event_type } => {
                // SMC call - typically PSCI
                // For now, treat as shutdown request
                log::info!("System event: type={}", event_type);
                Ok(VcpuAction::Shutdown)
            }
            VcpuExit::Exception { syndrome } => {
                log::warn!("Unhandled exception: syndrome={:#x}", syndrome);
                Err(HvfVcpuError::UnhandledExit(format!(
                    "Exception with syndrome {:#x}",
                    syndrome
                )))
            }
            VcpuExit::VTimerActivated => {
                // Virtual timer fired - re-enable and continue
                // For now, just continue
                Ok(VcpuAction::Continue)
            }
            VcpuExit::Unknown(reason) => {
                log::warn!("Unknown exit reason: {}", reason);
                Ok(VcpuAction::Continue)
            }
        }
    }

    /// Handles an MMIO read exit.
    fn handle_mmio_read(&mut self, addr: u64, len: usize) -> Result<(), HvfVcpuError> {
        let mut data = vec![0u8; len];

        // Try to read from a device on the MMIO bus
        if self.mmio_bus.read(addr, &mut data).is_err() {
            // No device at this address - return zeros
            log::debug!("MMIO read at unmapped address {:#x}, returning zeros", addr);
        }

        // Complete the MMIO read by writing the result to the destination register
        self.inner.complete_mmio_read(&data)?;

        Ok(())
    }

    /// Handles an MMIO write exit.
    fn handle_mmio_write(&mut self, addr: u64, data: &[u8]) -> Result<(), HvfVcpuError> {
        // Try to write to a device on the MMIO bus
        if self.mmio_bus.write(addr, data).is_err() {
            // No device at this address - ignore the write
            log::debug!(
                "MMIO write at unmapped address {:#x}, ignoring {} bytes",
                addr,
                data.len()
            );
        }

        // Advance PC past the faulting instruction
        self.inner.complete_mmio_write()?;

        Ok(())
    }

    /// Gets a general-purpose register value.
    pub fn get_reg(&self, reg: Aarch64Reg) -> Result<u64, HvfVcpuError> {
        Ok(self.inner.get_reg(reg)?)
    }

    /// Sets a general-purpose register value.
    pub fn set_reg(&mut self, reg: Aarch64Reg, value: u64) -> Result<(), HvfVcpuError> {
        Ok(self.inner.set_reg(reg, value)?)
    }

    /// Gets a system register value.
    pub fn get_sys_reg(&self, reg: Aarch64SysReg) -> Result<u64, HvfVcpuError> {
        Ok(self.inner.get_sys_reg(reg)?)
    }

    /// Sets a system register value.
    pub fn set_sys_reg(&mut self, reg: Aarch64SysReg, value: u64) -> Result<(), HvfVcpuError> {
        Ok(self.inner.set_sys_reg(reg, value)?)
    }

    /// Sets the virtual timer mask.
    pub fn set_vtimer_mask(&mut self, masked: bool) -> Result<(), HvfVcpuError> {
        Ok(self.inner.set_vtimer_mask(masked)?)
    }

    /// Gets a reference to the inner HVF vCPU.
    pub fn inner(&self) -> &HvfVcpu {
        &self.inner
    }

    /// Gets a mutable reference to the inner HVF vCPU.
    pub fn inner_mut(&mut self) -> &mut HvfVcpu {
        &mut self.inner
    }
}

#[cfg(test)]
mod tests {
    // Tests require hypervisor entitlement and are in tests.rs
}
