// Copyright 2020 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

/// Module with the implementation of a Bus that can hold devices.
pub mod bus;
/// VM interrupts implementation.
#[cfg(target_os = "linux")]
pub mod interrupts;
/// Module with Kvm implementation (Linux only).
#[cfg(target_os = "linux")]
pub mod kvm;
/// Module with GuestMemory implementation.
pub mod memory;
/// Resource manager for devices.
pub mod resources;
/// Module with Vcpu implementation (Linux only).
#[cfg(target_os = "linux")]
pub mod vcpu;
/// Module with Vm implementation (Linux only).
#[cfg(target_os = "linux")]
pub mod vm;

// macOS/HVF-specific modules
/// Module with HVF-based Vm implementation (macOS only).
#[cfg(target_os = "macos")]
pub mod hvf_vm;
/// Module with HVF-based Vcpu implementation (macOS only).
#[cfg(target_os = "macos")]
pub mod hvf_vcpu;
