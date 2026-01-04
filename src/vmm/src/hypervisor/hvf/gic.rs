// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! HVF GIC (Generic Interrupt Controller) implementation.
//!
//! This module provides interrupt controller support for the HVF backend.
//!
//! NOTE: Apple's Hypervisor.framework GIC APIs (hv_gic_*) are not publicly
//! documented and may not be available. This implementation provides a
//! stub that can be extended when the APIs become available.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::hypervisor::HypervisorError;

/// GIC (Generic Interrupt Controller) for HVF.
///
/// This is currently a stub implementation. Apple's hv_gic_* APIs are not
/// publicly available, so interrupt delivery must be handled differently
/// (e.g., via direct vCPU interrupt injection).
pub struct HvfGic {
    /// Whether the GIC has been "created".
    created: AtomicBool,
    /// Number of vCPUs the GIC is configured for.
    vcpu_count: u8,
}

impl HvfGic {
    /// Creates a new GIC instance.
    ///
    /// # Arguments
    ///
    /// * `vcpu_count` - The number of vCPUs in the VM
    ///
    /// # Note
    ///
    /// This is currently a stub. Real GIC support requires Apple's hv_gic_*
    /// APIs which are not publicly documented.
    pub fn new(vcpu_count: u8) -> Result<Self, HypervisorError> {
        // NOTE: hv_gic_create is not available in the public Hypervisor.framework
        // For now, we just track that we want a GIC
        Ok(Self {
            created: AtomicBool::new(true),
            vcpu_count,
        })
    }

    /// Returns the number of vCPUs this GIC is configured for.
    pub fn vcpu_count(&self) -> u8 {
        self.vcpu_count
    }

    /// Sends an SPI (Shared Peripheral Interrupt) to the GIC.
    ///
    /// # Arguments
    ///
    /// * `intid` - The interrupt ID (32-1019 for SPIs)
    ///
    /// # Note
    ///
    /// This is currently a stub and returns an error.
    pub fn send_spi(&self, intid: u32) -> Result<(), HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::InterruptController(
                "GIC not created".to_string(),
            ));
        }

        if intid < 32 || intid > 1019 {
            return Err(HypervisorError::InvalidArgument(format!(
                "Invalid SPI ID {}. SPIs must be in range 32-1019.",
                intid
            )));
        }

        // NOTE: hv_gic_send_spi is not available
        Err(HypervisorError::NotSupported(
            "GIC send_spi not implemented - hv_gic APIs not available".to_string(),
        ))
    }

    /// Sets the state of an SPI.
    ///
    /// # Note
    ///
    /// This is currently a stub and returns an error.
    pub fn set_spi_state(&self, intid: u32, _state: u32) -> Result<(), HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::InterruptController(
                "GIC not created".to_string(),
            ));
        }

        if intid < 32 || intid > 1019 {
            return Err(HypervisorError::InvalidArgument(format!(
                "Invalid SPI ID {}. SPIs must be in range 32-1019.",
                intid
            )));
        }

        // NOTE: hv_gic_set_spi_state is not available
        Err(HypervisorError::NotSupported(
            "GIC set_spi_state not implemented - hv_gic APIs not available".to_string(),
        ))
    }

    /// Gets the state of an SPI.
    ///
    /// # Note
    ///
    /// This is currently a stub and returns an error.
    pub fn get_spi_state(&self, intid: u32) -> Result<u32, HypervisorError> {
        if !self.created.load(Ordering::Acquire) {
            return Err(HypervisorError::InterruptController(
                "GIC not created".to_string(),
            ));
        }

        if intid < 32 || intid > 1019 {
            return Err(HypervisorError::InvalidArgument(format!(
                "Invalid SPI ID {}. SPIs must be in range 32-1019.",
                intid
            )));
        }

        // NOTE: hv_gic_get_spi_state is not available
        Err(HypervisorError::NotSupported(
            "GIC get_spi_state not implemented - hv_gic APIs not available".to_string(),
        ))
    }

    /// Returns whether the GIC has been created.
    pub fn is_created(&self) -> bool {
        self.created.load(Ordering::Acquire)
    }
}

impl Drop for HvfGic {
    fn drop(&mut self) {
        if self.created.swap(false, Ordering::AcqRel) {
            // NOTE: hv_gic_destroy is not available
            // Nothing to clean up for the stub implementation
        }
    }
}

// =============================================================================
// Common Interrupt IDs
// =============================================================================

/// Common ARM64 interrupt IDs.
#[allow(dead_code)]
pub mod intids {
    /// Virtual timer interrupt (PPI 27).
    pub const VTIMER: u32 = 27;

    /// Physical timer interrupt (PPI 30).
    pub const PTIMER: u32 = 30;

    /// First SPI (Shared Peripheral Interrupt).
    pub const SPI_START: u32 = 32;

    /// Serial console interrupt (typically SPI 33).
    pub const SERIAL: u32 = 33;

    /// RTC interrupt (typically SPI 34).
    pub const RTC: u32 = 34;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gic_create() {
        let gic = HvfGic::new(1).expect("Failed to create GIC");
        assert!(gic.is_created());
        assert_eq!(gic.vcpu_count(), 1);
    }

    #[test]
    fn test_gic_send_spi_not_supported() {
        let gic = HvfGic::new(1).expect("Failed to create GIC");
        // Should return NotSupported error since hv_gic APIs aren't available
        let result = gic.send_spi(33);
        assert!(result.is_err());
    }

    #[test]
    fn test_gic_invalid_spi() {
        let gic = HvfGic::new(1).expect("Failed to create GIC");
        // SPI must be >= 32
        let result = gic.send_spi(16);
        assert!(matches!(result, Err(HypervisorError::InvalidArgument(_))));
    }
}
