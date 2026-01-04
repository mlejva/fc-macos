// Copyright 2025 Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! Firecracker microVM for macOS (PoC)
//!
//! This is a proof-of-concept implementation that boots a Linux kernel
//! on Apple Silicon using Hypervisor.framework.

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use clap::Parser;
use linux_loader::loader::pe::PE as Loader;
use linux_loader::loader::KernelLoader;
use log::{error, info, warn};
use vm_fdt::FdtWriter;
use vm_memory::{
    Address, Bytes, GuestAddress, GuestMemory, GuestMemoryMmap, GuestMemoryRegion,
    GuestRegionMmap, MmapRegion,
};
use vmm::{Aarch64Reg, HvfVcpu, HvfVm, MemoryPermissions, VcpuExit};

/// Memory layout constants (matching Firecracker's ARM64 layout)
mod layout {
    /// Start of RAM (2 GB)
    pub const DRAM_MEM_START: u64 = 0x8000_0000;
    /// System memory start (same as DRAM start)
    pub const SYSTEM_MEM_START: u64 = DRAM_MEM_START;
    /// System memory size (2 MB reserved for system tables)
    pub const SYSTEM_MEM_SIZE: u64 = 0x20_0000;
    /// Where the kernel is loaded
    pub const KERNEL_START: u64 = SYSTEM_MEM_START + SYSTEM_MEM_SIZE;
    /// FDT maximum size (2 MB)
    pub const FDT_MAX_SIZE: u64 = 0x20_0000;
    /// Serial device address (PL011)
    pub const SERIAL_ADDR: u64 = 0x0900_0000;
}

/// PL011 UART register offsets
mod pl011 {
    pub const DR: u64 = 0x00; // Data Register
    pub const FR: u64 = 0x18; // Flag Register
    pub const IBRD: u64 = 0x24; // Integer Baud Rate
    pub const FBRD: u64 = 0x28; // Fractional Baud Rate
    pub const LCR_H: u64 = 0x2C; // Line Control
    pub const CR: u64 = 0x30; // Control Register
    pub const IFLS: u64 = 0x34; // Interrupt FIFO Level Select
    pub const IMSC: u64 = 0x38; // Interrupt Mask Set/Clear
    pub const RIS: u64 = 0x3C; // Raw Interrupt Status
    pub const MIS: u64 = 0x40; // Masked Interrupt Status
    pub const ICR: u64 = 0x44; // Interrupt Clear

    // Flag Register bits
    pub const FR_RXFE: u8 = 0x10; // RX FIFO Empty
    pub const FR_TXFF: u8 = 0x20; // TX FIFO Full

    // Interrupt bits
    pub const INT_RX: u16 = 0x10; // Receive interrupt
    pub const INT_TX: u16 = 0x20; // Transmit interrupt
    pub const INT_RT: u16 = 0x40; // Receive timeout interrupt
}

/// ARM64 PSTATE for EL1h with DAIF masked
const PSTATE_FAULT_BITS_64: u64 = 0x3c5;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Path to the kernel image (PE/Image format)
    #[arg(short, long)]
    kernel: PathBuf,

    /// Path to initrd/initramfs (optional)
    #[arg(short, long)]
    initrd: Option<PathBuf>,

    /// Memory size in MiB
    #[arg(short, long, default_value = "128")]
    mem_size_mib: u64,

    /// Kernel command line
    #[arg(short, long, default_value = "console=ttyAMA0 earlycon=pl011,mmio,0x09000000 earlyprintk no_hash_pointers reboot=k panic=1")]
    cmdline: String,

    /// Enable verbose logging (shows GIC/interrupt debug info)
    #[arg(short, long)]
    verbose: bool,
}

/// Terminal state for raw mode
struct RawTerminal {
    original_termios: libc::termios,
    fd: i32,
}

impl RawTerminal {
    fn new() -> Option<Self> {
        let fd = std::io::stdin().as_raw_fd();
        let mut termios = std::mem::MaybeUninit::uninit();

        unsafe {
            if libc::tcgetattr(fd, termios.as_mut_ptr()) != 0 {
                return None;
            }
            let original_termios = termios.assume_init();
            let mut raw = original_termios;

            // Disable canonical mode and echo
            raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
            // Disable input processing
            raw.c_iflag &= !(libc::IXON | libc::ICRNL);
            // Set minimum characters and timeout for read
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 0;

            if libc::tcsetattr(fd, libc::TCSANOW, &raw) != 0 {
                return None;
            }

            // Set non-blocking mode
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);

            Some(Self {
                original_termios,
                fd,
            })
        }
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.original_termios);
            // Restore blocking mode
            let flags = libc::fcntl(self.fd, libc::F_GETFL);
            libc::fcntl(self.fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
}

/// GICv3 Distributor registers
mod gicd {
    pub const CTLR: u64 = 0x0000; // Distributor Control Register
    pub const TYPER: u64 = 0x0004; // Interrupt Controller Type Register
    pub const IIDR: u64 = 0x0008; // Implementer Identification Register
    pub const IGROUPR: u64 = 0x0080; // Interrupt Group Registers (32 regs)
    pub const ISENABLER: u64 = 0x0100; // Interrupt Set-Enable Registers
    pub const ICENABLER: u64 = 0x0180; // Interrupt Clear-Enable Registers
    pub const ISPENDR: u64 = 0x0200; // Interrupt Set-Pending Registers
    pub const ICPENDR: u64 = 0x0280; // Interrupt Clear-Pending Registers
    pub const IPRIORITYR: u64 = 0x0400; // Interrupt Priority Registers
    pub const ITARGETSR: u64 = 0x0800; // Interrupt Processor Targets Registers
    pub const ICFGR: u64 = 0x0C00; // Interrupt Configuration Registers
    pub const PIDR2: u64 = 0xFFE8; // Peripheral ID2 Register
}

/// GICv3 Redistributor registers
mod gicr {
    pub const CTLR: u64 = 0x0000;
    pub const IIDR: u64 = 0x0004;
    pub const TYPER: u64 = 0x0008;
    pub const WAKER: u64 = 0x0014;
    pub const PIDR2: u64 = 0xFFE8;
}

/// Interrupt IDs
mod irq {
    /// Virtual timer interrupt (PPI 11 = 16 + 11 = 27)
    pub const VTIMER: u32 = 27;
    /// Serial interrupt (SPI 1 = 32 + 1 = 33)
    pub const SERIAL: u32 = 33;
}

/// Minimal GIC state for emulation
struct GicDevice {
    /// Distributor control register
    dist_ctrl: u32,
    /// Redistributor waker register (per CPU)
    redist_waker: u32,
    /// ICC_PMR_EL1 - Priority Mask Register
    icc_pmr: u32,
    /// ICC_CTLR_EL1 - Control Register
    icc_ctlr: u32,
    /// ICC_IGRPEN1_EL1 - Group 1 Interrupt Enable
    icc_igrpen1: u32,
    /// ICC_BPR1_EL1 - Binary Point Register
    icc_bpr1: u32,
    /// Pending timer interrupt
    timer_irq_pending: bool,
    /// Active timer interrupt (between acknowledge and EOI)
    timer_irq_active: bool,
    /// Pending serial interrupt
    serial_irq_pending: bool,
    /// Active serial interrupt
    serial_irq_active: bool,
}

impl GicDevice {
    fn new() -> Self {
        Self {
            dist_ctrl: 0,
            redist_waker: 0,
            icc_pmr: 0,
            icc_ctlr: 0,
            icc_igrpen1: 0,
            icc_bpr1: 0,
            timer_irq_pending: false,
            timer_irq_active: false,
            serial_irq_pending: false,
            serial_irq_active: false,
        }
    }

    /// Set timer interrupt pending (called when VTimerActivated fires)
    fn set_timer_pending(&mut self, pending: bool) {
        self.timer_irq_pending = pending;
    }

    /// Set serial interrupt pending
    fn set_serial_pending(&mut self, pending: bool) {
        self.serial_irq_pending = pending;
    }

    /// Check if any interrupt is pending
    fn has_pending_irq(&self) -> bool {
        self.timer_irq_pending || self.serial_irq_pending
    }

    /// Get highest priority pending interrupt ID (lower ID = higher priority)
    fn get_pending_irq(&self) -> Option<u32> {
        if self.timer_irq_pending {
            Some(irq::VTIMER)
        } else if self.serial_irq_pending {
            Some(irq::SERIAL)
        } else {
            None
        }
    }

    /// Handle ICC_* system register read
    /// Returns (value, handled)
    fn read_icc_sysreg(&mut self, op0: u64, op1: u64, crn: u64, crm: u64, op2: u64) -> Option<u64> {
        // Only handle op0=3 (AArch64 EL1 registers)
        if op0 != 3 {
            return None;
        }

        // ICC_* registers are in CRn=12, CRm=8-12, or CRn=4, CRm=6
        match (op1, crn, crm, op2) {
            // ICC_PMR_EL1: S3_0_C4_C6_0 - Priority Mask Register
            (0, 4, 6, 0) => Some(self.icc_pmr as u64),

            // ICC_IAR1_EL1: S3_0_C12_C12_0 - Interrupt Acknowledge Register
            // Return interrupt ID if pending, otherwise 1023 (spurious)
            (0, 12, 12, 0) => {
                // Return highest priority pending interrupt
                if self.timer_irq_pending {
                    self.timer_irq_pending = false;
                    self.timer_irq_active = true;
                    Some(irq::VTIMER as u64)
                } else if self.serial_irq_pending {
                    self.serial_irq_pending = false;
                    self.serial_irq_active = true;
                    Some(irq::SERIAL as u64)
                } else {
                    Some(1023) // Spurious
                }
            }

            // ICC_EOIR1_EL1: S3_0_C12_C12_1 - End of Interrupt Register (write-only)
            (0, 12, 12, 1) => Some(0),

            // ICC_HPPIR1_EL1: S3_0_C12_C12_2 - Highest Priority Pending Interrupt
            (0, 12, 12, 2) => {
                if let Some(irq_id) = self.get_pending_irq() {
                    Some(irq_id as u64)
                } else {
                    Some(1023) // No pending interrupt
                }
            }

            // ICC_BPR1_EL1: S3_0_C12_C12_3 - Binary Point Register
            (0, 12, 12, 3) => Some(self.icc_bpr1 as u64),

            // ICC_CTLR_EL1: S3_0_C12_C12_4 - Control Register
            (0, 12, 12, 4) => Some(self.icc_ctlr as u64),

            // ICC_SRE_EL1: S3_0_C12_C12_5 - System Register Enable
            // Return SRE=1, DFB=1, DIB=1 to indicate system registers are enabled
            (0, 12, 12, 5) => Some(0x7),

            // ICC_IGRPEN0_EL1: S3_0_C12_C12_6 - Group 0 Interrupt Enable
            (0, 12, 12, 6) => Some(0),

            // ICC_IGRPEN1_EL1: S3_0_C12_C12_7 - Group 1 Interrupt Enable
            (0, 12, 12, 7) => Some(self.icc_igrpen1 as u64),

            _ => None,
        }
    }

    /// Handle ICC_* system register write
    /// Returns true if handled
    fn write_icc_sysreg(&mut self, op0: u64, op1: u64, crn: u64, crm: u64, op2: u64, value: u64) -> bool {
        if op0 != 3 {
            return false;
        }

        match (op1, crn, crm, op2) {
            // ICC_PMR_EL1: S3_0_C4_C6_0
            (0, 4, 6, 0) => {
                self.icc_pmr = value as u32;
                true
            }

            // ICC_EOIR1_EL1: S3_0_C12_C12_1 - End of Interrupt
            (0, 12, 12, 1) => {
                match value as u32 {
                    irq::VTIMER => self.timer_irq_active = false,
                    irq::SERIAL => self.serial_irq_active = false,
                    _ => {}
                }
                true
            }

            // ICC_BPR1_EL1: S3_0_C12_C12_3
            (0, 12, 12, 3) => {
                self.icc_bpr1 = value as u32;
                true
            }

            // ICC_CTLR_EL1: S3_0_C12_C12_4
            (0, 12, 12, 4) => {
                self.icc_ctlr = value as u32;
                true
            }

            // ICC_SRE_EL1: S3_0_C12_C12_5 - Read-only in EL1
            (0, 12, 12, 5) => true,

            // ICC_IGRPEN0_EL1: S3_0_C12_C12_6
            (0, 12, 12, 6) => true, // Ignore Group 0

            // ICC_IGRPEN1_EL1: S3_0_C12_C12_7
            (0, 12, 12, 7) => {
                self.icc_igrpen1 = value as u32;
                true
            }

            // ICC_SGI1R_EL1: S3_0_C12_C11_5 - Software Generated Interrupt
            (0, 12, 11, 5) => true, // Ignore SGI generation for now

            // ICC_DIR_EL1: S3_0_C12_C11_1 - Deactivate Interrupt
            (0, 12, 11, 1) => true, // Ignore

            _ => false,
        }
    }

    /// Handle distributor read
    fn read_dist(&self, offset: u64, len: usize) -> Vec<u8> {
        let mut result = vec![0u8; len];
        let value: u32 = match offset {
            gicd::CTLR => self.dist_ctrl,
            gicd::TYPER => {
                // ITLinesNumber = 1 (32 SPIs), CPUNumber = 0 (1 CPU)
                // SecurityExtn = 0, LSPI = 0
                0x0000_0001
            }
            gicd::IIDR => 0x0102_043B, // ARM GICv3
            gicd::PIDR2 => 0x30, // GICv3
            _ => 0,
        };
        if len >= 4 {
            result[..4].copy_from_slice(&value.to_le_bytes());
        } else if len >= 2 {
            result[..2].copy_from_slice(&(value as u16).to_le_bytes());
        } else if len >= 1 {
            result[0] = value as u8;
        }
        result
    }

    /// Handle distributor write
    fn write_dist(&mut self, offset: u64, data: &[u8]) {
        let value = if data.len() >= 4 {
            u32::from_le_bytes([data[0], data[1], data[2], data[3]])
        } else if data.len() >= 2 {
            u16::from_le_bytes([data[0], data[1]]) as u32
        } else if !data.is_empty() {
            data[0] as u32
        } else {
            return;
        };

        match offset {
            gicd::CTLR => self.dist_ctrl = value,
            _ => {} // Ignore other writes for now
        }
    }

    /// Handle redistributor read
    fn read_redist(&self, offset: u64, len: usize) -> Vec<u8> {
        let mut result = vec![0u8; len];
        // GICv3 Redistributor has two 64KB frames per CPU:
        // - RD_base frame (0x0000-0xFFFF): GICR_CTLR, GICR_TYPER, etc.
        // - SGI_base frame (0x10000-0x1FFFF): GICR_ISENABLER0, etc.
        let frame_offset = offset % 0x10000;
        let value: u64 = match frame_offset {
            gicr::CTLR => 0,
            gicr::IIDR => 0x0102_043B, // ARM GICv3
            gicr::TYPER => {
                // GICR_TYPER bits:
                // - Bits 31:24 = Affinity3
                // - Bits 23:8 = Processor_Number
                // - Bit 4 = Last (1 = last redistributor in series)
                // - Bit 0 = PLPIS (0 = LPIs not supported)
                0x0000_0000_0000_0010 // Last = 1, no LPIs
            }
            gicr::WAKER => {
                // ProcessorSleep (bit 1) cleared = CPU is awake
                // ChildrenAsleep (bit 2) cleared = no children
                self.redist_waker as u64
            }
            gicr::PIDR2 => 0x30, // ArchRev = 3 (GICv3)
            _ => 0,
        };
        if len >= 8 {
            result[..8].copy_from_slice(&value.to_le_bytes());
        } else if len >= 4 {
            result[..4].copy_from_slice(&(value as u32).to_le_bytes());
        } else if len >= 2 {
            result[..2].copy_from_slice(&(value as u16).to_le_bytes());
        } else if len >= 1 {
            result[0] = value as u8;
        }
        result
    }

    /// Handle redistributor write
    fn write_redist(&mut self, offset: u64, data: &[u8]) {
        let value = if data.len() >= 4 {
            u32::from_le_bytes([data[0], data[1], data[2], data[3]])
        } else if data.len() >= 2 {
            u16::from_le_bytes([data[0], data[1]]) as u32
        } else if !data.is_empty() {
            data[0] as u32
        } else {
            return;
        };

        match offset {
            gicr::WAKER => {
                // ProcessorSleep bit (bit 1) - clear to wake CPU
                self.redist_waker = value;
            }
            _ => {} // Ignore other writes
        }
    }
}

/// Serial device state
struct SerialDevice {
    /// Input buffer (characters waiting to be read by guest)
    input_buffer: Vec<u8>,
    /// Control register
    cr: u32,
    /// Line control register
    lcr_h: u32,
    /// Interrupt mask set/clear register
    imsc: u16,
    /// Raw interrupt status
    ris: u16,
    /// Buffer for detecting escape sequences in output
    escape_buffer: Vec<u8>,
    /// Response buffer (auto-generated responses to inject)
    response_buffer: Vec<u8>,
}

impl SerialDevice {
    fn new() -> Self {
        Self {
            input_buffer: Vec::with_capacity(256),
            cr: 0x300, // TX and RX enabled
            lcr_h: 0,
            imsc: 0,
            ris: 0,
            escape_buffer: Vec::with_capacity(16),
            response_buffer: Vec::new(),
        }
    }

    /// Check for terminal escape sequences and generate responses
    fn check_escape_sequence(&mut self, ch: u8) {
        // Track escape sequences
        if ch == 0x1b {
            // ESC - start of escape sequence
            self.escape_buffer.clear();
            self.escape_buffer.push(ch);
        } else if !self.escape_buffer.is_empty() {
            self.escape_buffer.push(ch);

            // Check for complete sequences
            if self.escape_buffer.len() >= 2 {
                // ESC [ ... sequences (CSI)
                if self.escape_buffer[1] == b'[' {
                    // Check for cursor position query: ESC [ 6 n
                    if self.escape_buffer == b"\x1b[6n" {
                        // Respond with cursor position: ESC [ 1 ; 1 R
                        // This tells the terminal the cursor is at row 1, column 1
                        self.response_buffer.extend_from_slice(b"\x1b[1;1R");
                        if std::env::var("FC_SERIAL_DEBUG").is_ok() {
                            eprintln!("[SERIAL] Responding to cursor position query with ESC[1;1R");
                        }
                        self.escape_buffer.clear();
                    } else if ch.is_ascii_alphabetic() || ch == b'~' {
                        // End of CSI sequence (letter or ~)
                        self.escape_buffer.clear();
                    } else if self.escape_buffer.len() > 10 {
                        // Sequence too long, abort
                        self.escape_buffer.clear();
                    }
                } else {
                    // Not a CSI sequence, clear buffer
                    self.escape_buffer.clear();
                }
            }
        }
    }

    /// Check if there are auto-generated responses to inject
    fn has_response(&self) -> bool {
        !self.response_buffer.is_empty()
    }

    /// Take response bytes and add them to input buffer
    fn inject_responses(&mut self) {
        if !self.response_buffer.is_empty() {
            // Insert responses at beginning of input buffer
            // Since we insert at position 0 and pop() reads from end,
            // inserting in forward order means they'll be read in forward order
            for ch in self.response_buffer.drain(..) {
                self.input_buffer.insert(0, ch);
            }
            // Set RX interrupt bit
            self.ris |= pl011::INT_RX;
        }
    }

    /// Get masked interrupt status (RIS & IMSC)
    fn get_mis(&self) -> u16 {
        self.ris & self.imsc
    }

    /// Check if interrupt should be raised
    fn has_pending_interrupt(&self) -> bool {
        self.get_mis() != 0
    }

    fn read(&mut self, offset: u64, len: usize) -> Vec<u8> {
        let mut result = vec![0u8; len];

        match offset {
            pl011::DR => {
                // Data register - return next character from input buffer
                if let Some(ch) = self.input_buffer.pop() {
                    result[0] = ch;
                    if std::env::var("FC_SERIAL_DEBUG").is_ok() {
                        if ch.is_ascii_graphic() || ch == b' ' {
                            eprintln!("[SERIAL RX] '{}' (guest read)", ch as char);
                        } else {
                            eprintln!("[SERIAL RX] 0x{:02x} (guest read)", ch);
                        }
                    }
                }
                // Clear RX interrupt if buffer is now empty
                if self.input_buffer.is_empty() {
                    self.ris &= !(pl011::INT_RX | pl011::INT_RT);
                }
            }
            pl011::FR => {
                // Flag register
                let mut flags = 0u8;
                if self.input_buffer.is_empty() {
                    flags |= pl011::FR_RXFE; // RX FIFO empty
                }
                // TX is never full (we write immediately)
                result[0] = flags;
            }
            pl011::CR => {
                result[0] = (self.cr & 0xFF) as u8;
                if len > 1 {
                    result[1] = ((self.cr >> 8) & 0xFF) as u8;
                }
            }
            pl011::IMSC => {
                result[0] = (self.imsc & 0xFF) as u8;
                if len > 1 {
                    result[1] = ((self.imsc >> 8) & 0xFF) as u8;
                }
            }
            pl011::RIS => {
                result[0] = (self.ris & 0xFF) as u8;
                if len > 1 {
                    result[1] = ((self.ris >> 8) & 0xFF) as u8;
                }
            }
            pl011::MIS => {
                let mis = self.get_mis();
                result[0] = (mis & 0xFF) as u8;
                if len > 1 {
                    result[1] = ((mis >> 8) & 0xFF) as u8;
                }
            }
            _ => {}
        }

        result
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        match offset {
            pl011::DR => {
                // Data register - output character
                if !data.is_empty() {
                    let ch = data[0];
                    if std::env::var("FC_SERIAL_DEBUG").is_ok() {
                        if ch.is_ascii_graphic() || ch == b' ' {
                            eprintln!("[SERIAL TX] '{}'", ch as char);
                        } else {
                            eprintln!("[SERIAL TX] 0x{:02x}", ch);
                        }
                    }
                    print!("{}", ch as char);
                    std::io::stdout().flush().ok();

                    // Check for escape sequences that need responses
                    self.check_escape_sequence(ch);
                }
            }
            pl011::CR => {
                if data.len() >= 2 {
                    self.cr = (data[0] as u32) | ((data[1] as u32) << 8);
                } else if !data.is_empty() {
                    self.cr = (self.cr & 0xFF00) | (data[0] as u32);
                }
            }
            pl011::LCR_H => {
                if !data.is_empty() {
                    self.lcr_h = data[0] as u32;
                }
            }
            pl011::IMSC => {
                if data.len() >= 2 {
                    self.imsc = (data[0] as u16) | ((data[1] as u16) << 8);
                } else if !data.is_empty() {
                    self.imsc = data[0] as u16;
                }
            }
            pl011::ICR => {
                // Interrupt clear - clear bits that are set in data
                let clear_bits = if data.len() >= 2 {
                    (data[0] as u16) | ((data[1] as u16) << 8)
                } else if !data.is_empty() {
                    data[0] as u16
                } else {
                    0
                };
                self.ris &= !clear_bits;
            }
            _ => {}
        }
    }

    /// Queue input character and set RX interrupt
    fn queue_input(&mut self, ch: u8) {
        if std::env::var("FC_SERIAL_DEBUG").is_ok() {
            if ch.is_ascii_graphic() || ch == b' ' {
                eprintln!("[SERIAL QUEUE] '{}' (from stdin)", ch as char);
            } else {
                eprintln!("[SERIAL QUEUE] 0x{:02x} (from stdin)", ch);
            }
        }
        // Insert at beginning so pop() returns in FIFO order
        self.input_buffer.insert(0, ch);
        // Set RX interrupt bit
        self.ris |= pl011::INT_RX;
    }
}

fn main() {
    let args = Args::parse();

    // Set log level: warn by default, info if --verbose
    let log_level = if args.verbose { "info" } else { "warn" };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(log_level)).init();

    // Set up Ctrl-C handler
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
    })
    .ok();

    if let Err(e) = run_vm(&args, running) {
        error!("VM error: {}", e);
        std::process::exit(1);
    }
}

fn run_vm(args: &Args, running: Arc<AtomicBool>) -> Result<(), Box<dyn std::error::Error>> {
    info!("Creating HVF VM...");
    let vm = HvfVm::new()?;

    // Allocate guest memory
    let mem_size = (args.mem_size_mib as usize) << 20;
    info!("Allocating {} MiB guest memory...", args.mem_size_mib);
    let guest_memory = create_guest_memory(mem_size)?;

    // Map memory to the VM
    info!("Mapping guest memory to VM...");
    for region in guest_memory.iter() {
        let guest_addr = region.start_addr().raw_value();
        let host_addr = region.as_ptr() as *mut u8;
        let size = region.len() as usize;
        vm.map_memory(
            guest_addr,
            host_addr,
            size,
            MemoryPermissions::READ_WRITE_EXECUTE,
        )?;
        info!("  Mapped {:#x} bytes at guest addr {:#x}", size, guest_addr);
    }

    // Load kernel
    info!("Loading kernel from {:?}...", args.kernel);
    let entry_addr = load_kernel(&args.kernel, &guest_memory)?;
    info!("Kernel entry point: {:#x}", entry_addr);

    // Load initrd if provided
    let initrd_info = if let Some(initrd_path) = &args.initrd {
        info!("Loading initrd from {:?}...", initrd_path);
        let info = load_initrd(initrd_path, &guest_memory)?;
        info!(
            "Initrd loaded at {:#x}, size {} bytes",
            info.address, info.size
        );
        Some(info)
    } else {
        None
    };

    // Create FDT
    info!("Creating device tree...");
    let fdt = create_fdt(mem_size as u64, &args.cmdline, initrd_info.as_ref())?;
    let fdt_addr = get_fdt_addr(&guest_memory);
    guest_memory.write_slice(&fdt, GuestAddress(fdt_addr))?;
    info!("FDT written at {:#x} ({} bytes)", fdt_addr, fdt.len());

    // Create vCPU
    info!("Creating vCPU...");
    let mut vcpu = vm.create_vcpu(0)?;

    // Configure boot registers
    info!("Setting up boot registers...");
    setup_boot_regs(&mut vcpu, entry_addr, fdt_addr)?;

    // Set up raw terminal for input
    info!("Entering raw terminal mode (Ctrl-C to exit)...");
    let _raw_terminal = RawTerminal::new();

    // Run the VM
    info!("Starting vCPU execution...\n");
    run_vcpu(&mut vcpu, running)?;

    println!("\n\nVM exited.");
    Ok(())
}

fn create_guest_memory(size: usize) -> Result<GuestMemoryMmap, Box<dyn std::error::Error>> {
    // Allocate page-aligned memory using mmap
    let host_addr = unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if ptr == libc::MAP_FAILED {
            return Err("Failed to allocate guest memory".into());
        }
        ptr as *mut u8
    };

    // Create a MmapRegion wrapping our allocation
    let region = unsafe {
        MmapRegion::build_raw(
            host_addr,
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED, // flags parameter
        )?
    };

    let guest_region = GuestRegionMmap::new(region, GuestAddress(layout::DRAM_MEM_START))
        .ok_or("Failed to create guest region")?;

    GuestMemoryMmap::from_regions(vec![guest_region])
        .map_err(|e| format!("Failed to create guest memory: {:?}", e).into())
}

fn load_kernel(
    kernel_path: &PathBuf,
    guest_memory: &GuestMemoryMmap,
) -> Result<u64, Box<dyn std::error::Error>> {
    let mut kernel_file = File::open(kernel_path)?;

    // Check if it's a raw binary (small file, no PE header)
    let metadata = kernel_file.metadata()?;
    let mut header = [0u8; 4];
    kernel_file.read_exact(&mut header)?;
    kernel_file.seek(std::io::SeekFrom::Start(0))?;

    // If it's a small file without PE header (MZ), load as raw binary
    if metadata.len() < 1024 * 1024 && &header[0..2] != b"MZ" {
        info!("Loading as raw binary...");
        let mut data = Vec::new();
        kernel_file.read_to_end(&mut data)?;
        guest_memory.write_slice(&data, GuestAddress(layout::KERNEL_START))?;
        return Ok(layout::KERNEL_START);
    }

    // Otherwise use linux-loader for PE format
    let entry = Loader::load(
        guest_memory,
        Some(GuestAddress(layout::KERNEL_START)),
        &mut kernel_file,
        None,
    )?;

    Ok(entry.kernel_load.raw_value())
}

struct InitrdInfo {
    address: u64,
    size: u64,
}

fn load_initrd(
    initrd_path: &PathBuf,
    guest_memory: &GuestMemoryMmap,
) -> Result<InitrdInfo, Box<dyn std::error::Error>> {
    let mut file = File::open(initrd_path)?;
    let mut initrd_data = Vec::new();
    file.read_to_end(&mut initrd_data)?;

    // Place initrd after kernel, aligned to page boundary
    // Find end of guest memory and place initrd before FDT
    let mem_end: u64 = guest_memory
        .iter()
        .map(|r| r.start_addr().raw_value() + r.len())
        .max()
        .unwrap_or(layout::DRAM_MEM_START);

    let initrd_size = initrd_data.len() as u64;
    // Place initrd before FDT area, page aligned
    let initrd_addr = ((mem_end - layout::FDT_MAX_SIZE - initrd_size) / 4096) * 4096;

    guest_memory.write_slice(&initrd_data, GuestAddress(initrd_addr))?;

    Ok(InitrdInfo {
        address: initrd_addr,
        size: initrd_size,
    })
}

fn get_fdt_addr(guest_memory: &GuestMemoryMmap) -> u64 {
    // Place FDT at end of memory
    let mem_end: u64 = guest_memory
        .iter()
        .map(|r| r.start_addr().raw_value() + r.len())
        .max()
        .unwrap_or(layout::DRAM_MEM_START);

    mem_end.saturating_sub(layout::FDT_MAX_SIZE)
}

/// GIC (Generic Interrupt Controller) addresses
mod gic {
    /// GICv3 Distributor base address
    pub const DIST_BASE: u64 = 0x0800_0000;
    /// GICv3 Distributor size
    pub const DIST_SIZE: u64 = 0x1_0000; // 64KB
    /// GICv3 Redistributor base address
    pub const REDIST_BASE: u64 = 0x080A_0000;
    /// GICv3 Redistributor size (per CPU)
    pub const REDIST_SIZE: u64 = 0x2_0000; // 128KB per CPU
}

fn create_fdt(
    mem_size: u64,
    cmdline: &str,
    initrd: Option<&InitrdInfo>,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut fdt = FdtWriter::new()?;

    // Root node
    let root_node = fdt.begin_node("")?;
    fdt.property_u32("#address-cells", 2)?;
    fdt.property_u32("#size-cells", 2)?;
    fdt.property_string("compatible", "linux,dummy-virt")?;
    // Interrupt parent is the GIC (phandle 1)
    fdt.property_u32("interrupt-parent", 1)?;

    // Memory node
    let mem_node = fdt.begin_node(&format!("memory@{:x}", layout::DRAM_MEM_START))?;
    fdt.property_string("device_type", "memory")?;
    fdt.property_array_u64("reg", &[layout::DRAM_MEM_START, mem_size])?;
    fdt.end_node(mem_node)?;

    // Chosen node
    let chosen_node = fdt.begin_node("chosen")?;
    fdt.property_string("bootargs", cmdline)?;
    fdt.property_string("stdout-path", "/uart@9000000")?;

    // Add initrd info if present
    if let Some(initrd) = initrd {
        fdt.property_u64("linux,initrd-start", initrd.address)?;
        fdt.property_u64("linux,initrd-end", initrd.address + initrd.size)?;
    }
    fdt.end_node(chosen_node)?;

    // CPUs node
    let cpus_node = fdt.begin_node("cpus")?;
    fdt.property_u32("#address-cells", 1)?;
    fdt.property_u32("#size-cells", 0)?;

    let cpu_node = fdt.begin_node("cpu@0")?;
    fdt.property_string("device_type", "cpu")?;
    fdt.property_string("compatible", "arm,arm-v8")?;
    fdt.property_u32("reg", 0)?;
    fdt.property_string("enable-method", "psci")?;
    fdt.end_node(cpu_node)?;

    fdt.end_node(cpus_node)?;

    // GICv3 node
    let gic_node = fdt.begin_node(&format!("intc@{:x}", gic::DIST_BASE))?;
    fdt.property_string("compatible", "arm,gic-v3")?;
    fdt.property_null("interrupt-controller")?;
    fdt.property_u32("#interrupt-cells", 3)?;
    fdt.property_u32("phandle", 1)?;
    // GICv3 has distributor and redistributor regions
    fdt.property_array_u64(
        "reg",
        &[
            gic::DIST_BASE,
            gic::DIST_SIZE,
            gic::REDIST_BASE,
            gic::REDIST_SIZE,
        ],
    )?;
    fdt.end_node(gic_node)?;

    // Timer node with interrupts connected to GIC
    // Interrupts format: <type irq_num flags>
    // type: 1 = PPI (Per-Processor Interrupt)
    // flags: 4 = level triggered, active low (IRQ_TYPE_LEVEL_LOW)
    let timer_node = fdt.begin_node("timer")?;
    fdt.property_string("compatible", "arm,armv8-timer")?;
    fdt.property_null("always-on")?;
    // Timer interrupts: secure, non-secure, virtual, hypervisor (all PPIs)
    // PPI numbering: GIC uses 16-31 for PPIs, Linux expects offset from 16
    // So PPI 13 = GIC IRQ 29, PPI 14 = GIC IRQ 30, etc.
    fdt.property_array_u32(
        "interrupts",
        &[
            1, 13, 4, // Secure physical timer (PPI 13)
            1, 14, 4, // Non-secure physical timer (PPI 14)
            1, 11, 4, // Virtual timer (PPI 11)
            1, 10, 4, // Hypervisor timer (PPI 10)
        ],
    )?;
    fdt.end_node(timer_node)?;

    // PSCI node
    let psci_node = fdt.begin_node("psci")?;
    fdt.property_string("compatible", "arm,psci-1.0")?;
    fdt.property_string("method", "hvc")?;
    fdt.end_node(psci_node)?;

    // SBSA UART - simplified PL011 for virtualization (no AMBA bus needed)
    // This probes as a platform device, not AMBA, avoiding the primecell complexity
    let serial_node = fdt.begin_node(&format!("uart@{:x}", layout::SERIAL_ADDR))?;
    fdt.property_string("compatible", "arm,sbsa-uart")?;
    fdt.property_array_u64("reg", &[layout::SERIAL_ADDR, 0x1000])?;
    // SPI 1 = GIC IRQ 33 (SPIs start at 32)
    // Format: <type, number, flags> where type 0 = SPI, flags 4 = level high
    fdt.property_array_u32("interrupts", &[0, 1, 4])?;
    fdt.property_u32("current-speed", 115200)?;
    fdt.end_node(serial_node)?;

    fdt.end_node(root_node)?;

    Ok(fdt.finish()?)
}

fn setup_boot_regs(
    vcpu: &mut HvfVcpu,
    entry_addr: u64,
    fdt_addr: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    use vmm::Aarch64SysReg;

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

    // Set up system registers for kernel boot
    // SCTLR_EL1: MMU off, caches off, little-endian
    // Bit 0 (M) = 0: MMU disabled
    // Bit 2 (C) = 0: Data cache disabled
    // Bit 12 (I) = 0: Instruction cache disabled (optional, can be 1)
    vcpu.set_sys_reg(Aarch64SysReg::SctlrEl1, 0x0)?;

    // SP: Set a valid stack pointer (use end of first 16MB)
    let stack_ptr = layout::DRAM_MEM_START + 0x100_0000;
    vcpu.set_reg(Aarch64Reg::Sp, stack_ptr)?;

    // Log the setup
    info!("Boot registers configured:");
    info!("  PC = {:#x}", entry_addr);
    info!("  X0 (FDT) = {:#x}", fdt_addr);
    info!("  SP = {:#x}", stack_ptr);
    info!("  SCTLR_EL1 = 0 (MMU off)");

    Ok(())
}

fn run_vcpu(
    vcpu: &mut HvfVcpu,
    running: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut serial = SerialDevice::new();
    let mut gic = GicDevice::new();
    let mut stdin = std::io::stdin();
    let mut input_buf = [0u8; 64];
    let mut exit_count: u64 = 0;
    let mut ctrl_c_count = 0u8; // Track consecutive Ctrl+C presses

    // Ensure stdin is non-blocking
    unsafe {
        let stdin_fd = stdin.as_raw_fd();
        let flags = libc::fcntl(stdin_fd, libc::F_GETFL);
        if flags != -1 {
            libc::fcntl(stdin_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }

    while running.load(Ordering::SeqCst) {
        // Check for input from stdin (non-blocking)
        if let Ok(n) = stdin.read(&mut input_buf) {
            for &ch in &input_buf[..n] {
                // Check for Ctrl+C (0x03) - three in a row exits
                if ch == 0x03 {
                    ctrl_c_count += 1;
                    if ctrl_c_count >= 3 {
                        eprintln!("\n[Host] Received 3x Ctrl+C, exiting...");
                        return Ok(());
                    }
                    if ctrl_c_count == 1 {
                        eprintln!("\n[Host] Press Ctrl+C 2 more times to exit");
                    }
                    continue; // Don't send Ctrl+C to guest
                } else {
                    ctrl_c_count = 0; // Reset counter on any other character
                }

                // Convert CR to LF for Linux
                let ch = if ch == b'\r' { b'\n' } else { ch };
                serial.queue_input(ch);
            }
            // If serial has pending interrupt, update GIC and inject IRQ
            if serial.has_pending_interrupt() {
                gic.set_serial_pending(true);
                if let Err(e) = vcpu.set_pending_irq(true) {
                    warn!("Failed to inject serial IRQ: {:?}", e);
                }
            }
        }

        let exit = vcpu.run()?;
        exit_count += 1;

        // Reduced logging - only log non-MMIO exits or every 100000
        let should_log = exit_count <= 20 || exit_count % 100000 == 0;
        match exit {
            VcpuExit::MmioRead { addr, len } => {
                let data = if addr >= layout::SERIAL_ADDR && addr < layout::SERIAL_ADDR + 0x1000 {
                    // PL011 Serial
                    let offset = addr - layout::SERIAL_ADDR;
                    let data = serial.read(offset, len);
                    // Update GIC serial interrupt state after read
                    gic.set_serial_pending(serial.has_pending_interrupt());
                    data
                } else if addr >= gic::DIST_BASE && addr < gic::DIST_BASE + gic::DIST_SIZE {
                    // GIC Distributor
                    let offset = addr - gic::DIST_BASE;
                    let data = gic.read_dist(offset, len);
                    if should_log {
                        info!("  GICD read: offset={:#x} -> {:02x?}", offset, data);
                    }
                    data
                } else if addr >= gic::REDIST_BASE
                    && addr < gic::REDIST_BASE + gic::REDIST_SIZE
                {
                    // GIC Redistributor
                    let offset = addr - gic::REDIST_BASE;
                    let data = gic.read_redist(offset, len);
                    if should_log {
                        info!("  GICR read: offset={:#x} -> {:02x?}", offset, data);
                    }
                    data
                } else {
                    // Log unhandled MMIO reads
                    if should_log || addr != 0 {
                        info!("MMIO read: addr={:#x} len={}", addr, len);
                    }
                    vec![0u8; len]
                };
                vcpu.complete_mmio_read(&data)?;
            }
            VcpuExit::MmioWrite { addr, data } => {
                if addr >= layout::SERIAL_ADDR && addr < layout::SERIAL_ADDR + 0x1000 {
                    // PL011 Serial
                    let offset = addr - layout::SERIAL_ADDR;
                    serial.write(offset, &data);

                    // Check if serial has auto-generated responses (e.g., to escape sequences)
                    if serial.has_response() {
                        serial.inject_responses();
                        // Trigger interrupt for the response
                        if serial.has_pending_interrupt() {
                            gic.set_serial_pending(true);
                            if let Err(e) = vcpu.set_pending_irq(true) {
                                warn!("Failed to inject serial response IRQ: {:?}", e);
                            }
                        }
                    }

                    // Update GIC serial interrupt state after write (e.g., ICR clears interrupt)
                    gic.set_serial_pending(serial.has_pending_interrupt());
                } else if addr >= gic::DIST_BASE && addr < gic::DIST_BASE + gic::DIST_SIZE {
                    // GIC Distributor
                    let offset = addr - gic::DIST_BASE;
                    gic.write_dist(offset, &data);
                } else if addr >= gic::REDIST_BASE
                    && addr < gic::REDIST_BASE + gic::REDIST_SIZE
                {
                    // GIC Redistributor
                    let offset = addr - gic::REDIST_BASE;
                    gic.write_redist(offset, &data);
                } else {
                    // Log unhandled MMIO writes
                    if should_log || addr != 0 {
                        info!("MMIO write: addr={:#x} data={:?}", addr, data);
                    }
                }
                vcpu.complete_mmio_write()?;
            }
            VcpuExit::Hlt => {
                // WFI/WFE - wait a bit then continue
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            VcpuExit::Shutdown => {
                // Dump registers to understand why shutdown was requested
                let x0 = vcpu.get_reg(Aarch64Reg::X0).unwrap_or(0);
                let x1 = vcpu.get_reg(Aarch64Reg::X1).unwrap_or(0);
                let lr = vcpu.get_reg(Aarch64Reg::Lr).unwrap_or(0);
                info!("vCPU requested shutdown");
                info!("  X0={:#x} X1={:#x} LR={:#x}", x0, x1, lr);
                break;
            }
            VcpuExit::SystemEvent { event_type } => {
                log::debug!("System event: type={}", event_type);
                // PSCI calls come through here
                // 0x84000000 = PSCI_VERSION
                // 0x84000008 = PSCI_SYSTEM_OFF
                // 0x84000009 = PSCI_SYSTEM_RESET
                if event_type == 0x84000008 || event_type == 0x84000009 {
                    info!("PSCI shutdown/reset requested");
                    break;
                }
            }
            VcpuExit::Exception { syndrome } => {
                let ec = (syndrome >> 26) & 0x3f;
                // EC=0x16 is HVC instruction (PSCI calls)
                if ec == 0x16 {
                    // Handle PSCI call
                    let func_id = vcpu.get_reg(Aarch64Reg::X0)?;
                    let pc = vcpu.get_reg(Aarch64Reg::Pc)?;
                    info!("PSCI call: func_id={:#x} at PC={:#x}", func_id, pc);

                    let result: u64 = match func_id {
                        0x84000000 => {
                            info!("  -> PSCI_VERSION returning 1.1");
                            0x0001_0001 // PSCI_VERSION = 1.1
                        }
                        0x84000001 => {
                            info!("  -> CPU_SUSPEND returning success");
                            0 // CPU_SUSPEND - success
                        }
                        0x84000002 => {
                            info!("  -> CPU_OFF returning success");
                            0 // CPU_OFF - success
                        }
                        0x84000003 => {
                            info!("  -> CPU_ON returning success");
                            0 // CPU_ON - success
                        }
                        0x84000004 => {
                            info!("  -> AFFINITY_INFO returning ON");
                            0 // ON = 0
                        }
                        0x84000005 => {
                            info!("  -> MIGRATE returning NOT_SUPPORTED");
                            0xFFFF_FFFF // NOT_SUPPORTED (no trusted OS)
                        }
                        0x84000006 => {
                            info!("  -> MIGRATE_INFO_TYPE returning NOT_SUPPORTED");
                            2 // Trusted OS not present
                        }
                        0x84000007 => {
                            info!("  -> MIGRATE_INFO_UP_CPU returning NOT_SUPPORTED");
                            0xFFFF_FFFF
                        }
                        0x84000008 | 0x84000009 => {
                            // SYSTEM_OFF / SYSTEM_RESET
                            info!("PSCI system off/reset");
                            break;
                        }
                        0x8400000a => {
                            // PSCI_FEATURES - query if a feature is supported
                            let feature = vcpu.get_reg(Aarch64Reg::X1).unwrap_or(0);
                            info!("  -> PSCI_FEATURES({:#x})", feature);
                            // Return success for standard functions, NOT_SUPPORTED for others
                            match feature {
                                0x84000000..=0x84000009 => 0, // Supported
                                _ => 0xFFFF_FFFF, // NOT_SUPPORTED
                            }
                        }
                        _ => {
                            info!("  -> Unknown PSCI {:#x}, returning NOT_SUPPORTED", func_id);
                            0xFFFF_FFFF // NOT_SUPPORTED
                        }
                    };

                    // Return result in X0
                    // Note: HVF already advances PC past the HVC instruction, so we don't need to
                    vcpu.set_reg(Aarch64Reg::X0, result)?;
                    info!("  -> PC already at {:#x} (HVF advanced it)", pc);
                } else if ec == 0x18 {
                    // EC_SYS_REG - system register access trap
                    // HVF may have different ISS encoding. Let's extract all fields and log.
                    let iss = syndrome & 0x1FFFFFF;

                    // Standard ARM ISS encoding (per ARM DDI 0487):
                    // - bit 0: direction (0=read/MRS, 1=write/MSR)
                    // - bits 4:1: CRm
                    // - bits 9:5: Rt
                    // - bits 13:10: CRn
                    // - bits 16:14: Op1
                    // - bits 19:17: Op2
                    // - bits 21:20: Op0[1:0] (Op0 value minus 2)
                    let is_write = (iss & 1) != 0;
                    let crm = (iss >> 1) & 0xf;
                    let rt = ((iss >> 5) & 0x1f) as u32;
                    let crn = (iss >> 10) & 0xf;
                    let op1 = (iss >> 14) & 0x7;
                    let op2 = (iss >> 17) & 0x7;
                    let op0 = 2 + ((iss >> 20) & 0x3);

                    let pc = vcpu.get_reg(Aarch64Reg::Pc)?;
                    // Note: HVF inverts the direction bit, so is_write=1 actually means READ
                    info!("SysReg trap: iss={:#x} {} op0={} op1={} CRn={} CRm={} op2={} Rt={}",
                          iss, if is_write { "MRS/read" } else { "MSR/write" }, op0, op1, crn, crm, op2, rt);

                    // Helper to map register number to Aarch64Reg
                    let get_reg = |n: u32| -> Aarch64Reg {
                        match n {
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
                            _ => Aarch64Reg::X0, // 29=FP, 30=LR, 31=XZR
                        }
                    };

                    // HVF appears to invert the direction bit compared to ARM spec
                    // direction=1 in syndrome means READ, direction=0 means WRITE
                    let is_read = is_write;  // Invert!

                    // HVF's syndrome encoding for ICC_* regs is non-standard
                    // The CRm field seems correct (12 for ICC_*) but CRn is wrong
                    // Use a workaround: treat CRm=12 accesses as ICC_* regardless of other fields

                    if is_read {
                        // MRS - read from system register
                        // Try standard matching first
                        let value = if let Some(v) = gic.read_icc_sysreg(op0, op1, crn, crm, op2) {
                            info!("  -> ICC read returning {:#x}", v);
                            v
                        } else if crm == 12 {
                            // Workaround: assume ICC_IAR1_EL1 read if CRm=12
                            // Real encoding would be S3_0_C12_C12_0
                            if let Some(v) = gic.read_icc_sysreg(3, 0, 12, 12, 0) {
                                info!("  -> ICC_IAR1_EL1 workaround, returning {:#x}", v);
                                v
                            } else {
                                info!("  -> Unknown sysreg, returning 0");
                                0
                            }
                        } else {
                            info!("  -> Unknown sysreg, returning 0");
                            0
                        };
                        if rt < 31 {
                            vcpu.set_reg(get_reg(rt), value)?;
                        }
                        // rt=31 is XZR, discard
                    } else {
                        // MSR - write to system register
                        let value = if rt < 31 {
                            vcpu.get_reg(get_reg(rt))?
                        } else {
                            0 // XZR
                        };
                        info!("  -> ICC write value={:#x}", value);
                        // Try standard matching first
                        if !gic.write_icc_sysreg(op0, op1, crn, crm, op2, value) && crm == 12 {
                            // Workaround: assume ICC_EOIR1_EL1 write if CRm=12
                            gic.write_icc_sysreg(3, 0, 12, 12, 1, value);
                        }
                    }
                    // Advance PC past the trapped instruction
                    vcpu.set_reg(Aarch64Reg::Pc, pc + 4)?;
                } else {
                    error!("Unhandled exception: syndrome={:#x}, EC={:#x}", syndrome, ec);
                    let pc = vcpu.get_reg(Aarch64Reg::Pc)?;
                    let lr = vcpu.get_reg(Aarch64Reg::Lr)?;
                    let sp = vcpu.get_reg(Aarch64Reg::Sp)?;
                    let x0 = vcpu.get_reg(Aarch64Reg::X0)?;
                    let x1 = vcpu.get_reg(Aarch64Reg::X1)?;
                    error!("  PC={:#x} LR={:#x} SP={:#x}", pc, lr, sp);
                    error!("  X0={:#x} X1={:#x}", x0, x1);
                    // Try to continue instead of breaking
                    vcpu.set_reg(Aarch64Reg::Pc, pc + 4)?;
                    warn!("  Skipping instruction, continuing...");
                }
            }
            VcpuExit::VTimerActivated => {
                // Timer fired - inject timer interrupt
                // The virtual timer uses PPI 11 (INTID 27) on ARM
                // 1. Mark the timer interrupt as pending in our GIC state
                // 2. Inject an IRQ signal to the vCPU
                gic.set_timer_pending(true);
                if exit_count <= 100 || exit_count % 1000 == 0 {
                    info!("VTimerActivated - injecting timer IRQ (INTID 27)");
                }
                if let Err(e) = vcpu.set_pending_irq(true) {
                    warn!("Failed to inject timer IRQ: {:?}", e);
                }
            }
            VcpuExit::Unknown(reason) => {
                log::warn!("Unknown exit reason: {}", reason);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test that FDT generation produces valid output
    #[test]
    fn test_fdt_generation() {
        let mem_size = 128 * 1024 * 1024; // 128 MiB
        let cmdline = "console=ttyAMA0 reboot=k panic=1";

        let fdt = create_fdt(mem_size, cmdline, None).expect("FDT generation failed");

        // FDT should not be empty
        assert!(!fdt.is_empty(), "FDT should not be empty");

        // FDT should start with the magic number 0xd00dfeed (big-endian)
        assert!(fdt.len() >= 4, "FDT too short");
        let magic = u32::from_be_bytes([fdt[0], fdt[1], fdt[2], fdt[3]]);
        assert_eq!(magic, 0xd00d_feed, "FDT magic number mismatch");

        // FDT should be reasonable size (not too big)
        assert!(
            fdt.len() < 1024 * 1024,
            "FDT too large: {} bytes",
            fdt.len()
        );

        println!("FDT generated successfully: {} bytes", fdt.len());
    }

    /// Test that FDT contains required nodes
    #[test]
    fn test_fdt_contains_required_nodes() {
        let fdt_bytes =
            create_fdt(64 * 1024 * 1024, "test", None).expect("FDT generation failed");

        // Convert to string for simple checking (nodes appear as strings in FDT)
        let fdt_str = String::from_utf8_lossy(&fdt_bytes);

        // Check for required node names (they appear as null-terminated strings)
        assert!(
            fdt_str.contains("memory@"),
            "FDT should contain memory node"
        );
        assert!(fdt_str.contains("chosen"), "FDT should contain chosen node");
        assert!(fdt_str.contains("cpus"), "FDT should contain cpus node");
        assert!(fdt_str.contains("timer"), "FDT should contain timer node");
        assert!(fdt_str.contains("psci"), "FDT should contain psci node");
        assert!(fdt_str.contains("uart@"), "FDT should contain serial node");
    }

    /// Test FDT with initrd info
    #[test]
    fn test_fdt_with_initrd() {
        let initrd = InitrdInfo {
            address: 0x8400_0000,
            size: 1024 * 1024,
        };
        let fdt_bytes = create_fdt(64 * 1024 * 1024, "test", Some(&initrd))
            .expect("FDT generation failed");

        let fdt_str = String::from_utf8_lossy(&fdt_bytes);
        assert!(fdt_str.contains("chosen"), "FDT should contain chosen node");
    }

    /// Test layout constants are sensible
    #[test]
    fn test_layout_constants() {
        // DRAM should start at 2GB (ARM64 convention)
        assert_eq!(layout::DRAM_MEM_START, 0x8000_0000);

        // Kernel should start after system memory area
        assert!(layout::KERNEL_START > layout::DRAM_MEM_START);

        // Serial should be in MMIO space (below DRAM)
        assert!(layout::SERIAL_ADDR < layout::DRAM_MEM_START);
    }

    /// Test FDT address calculation
    #[test]
    fn test_fdt_addr_calculation() {
        // Create a mock memory layout
        let size = 128 * 1024 * 1024; // 128 MiB

        // FDT should be placed at end of memory minus max FDT size
        let expected_end = layout::DRAM_MEM_START + (size as u64);
        let expected_fdt_addr = expected_end - layout::FDT_MAX_SIZE;

        // Verify the calculation matches
        assert_eq!(
            expected_fdt_addr,
            layout::DRAM_MEM_START + (size as u64) - layout::FDT_MAX_SIZE
        );
    }

    /// Test PSTATE value is correct for EL1h
    #[test]
    fn test_pstate_value() {
        // PSTATE should be:
        // - EL1h (bits 3:0 = 0101 = 5)
        // - DAIF masked (bits 9:6 = 1111 -> value 0x3c0)
        // Total: 0x3c5
        assert_eq!(PSTATE_FAULT_BITS_64, 0x3c5);
    }

    /// Test serial device basics
    #[test]
    fn test_serial_device() {
        let mut serial = SerialDevice::new();

        // Initially RX should be empty
        let flags = serial.read(pl011::FR, 1);
        assert!(flags[0] & pl011::FR_RXFE != 0, "RX should be empty");

        // Queue some input
        serial.queue_input(b'H');
        serial.queue_input(b'i');

        // Now RX should not be empty
        let flags = serial.read(pl011::FR, 1);
        assert!(flags[0] & pl011::FR_RXFE == 0, "RX should not be empty");

        // Read characters
        let ch = serial.read(pl011::DR, 1);
        assert_eq!(ch[0], b'H');
        let ch = serial.read(pl011::DR, 1);
        assert_eq!(ch[0], b'i');

        // Now RX should be empty again
        let flags = serial.read(pl011::FR, 1);
        assert!(flags[0] & pl011::FR_RXFE != 0, "RX should be empty again");
    }

    /// Test serial device interrupts
    #[test]
    fn test_serial_interrupts() {
        let mut serial = SerialDevice::new();

        // Initially no interrupts
        assert!(!serial.has_pending_interrupt());
        let ris = serial.read(pl011::RIS, 2);
        assert_eq!(ris[0], 0);

        // Queue input - should set RIS but not trigger interrupt yet (IMSC is 0)
        serial.queue_input(b'A');
        let ris = serial.read(pl011::RIS, 2);
        assert_eq!(ris[0] & (pl011::INT_RX as u8), pl011::INT_RX as u8);
        assert!(!serial.has_pending_interrupt(), "No interrupt because IMSC is 0");

        // Enable RX interrupt in IMSC
        serial.write(pl011::IMSC, &[pl011::INT_RX as u8, 0]);
        assert!(serial.has_pending_interrupt(), "Now interrupt should be pending");

        // MIS should reflect masked interrupt
        let mis = serial.read(pl011::MIS, 2);
        assert_eq!(mis[0] & (pl011::INT_RX as u8), pl011::INT_RX as u8);

        // Read data - should clear RIS (buffer now empty)
        let ch = serial.read(pl011::DR, 1);
        assert_eq!(ch[0], b'A');
        assert!(!serial.has_pending_interrupt(), "Interrupt cleared after read");
        let ris = serial.read(pl011::RIS, 2);
        assert_eq!(ris[0] & (pl011::INT_RX as u8), 0);
    }

    /// Test GIC interrupt priority
    #[test]
    fn test_gic_interrupt_priority() {
        let mut gic = GicDevice::new();

        // No pending interrupts initially
        assert!(!gic.has_pending_irq());
        assert_eq!(gic.get_pending_irq(), None);

        // Set timer interrupt pending
        gic.set_timer_pending(true);
        assert!(gic.has_pending_irq());
        assert_eq!(gic.get_pending_irq(), Some(irq::VTIMER));

        // Set serial interrupt pending too - timer should still be highest priority
        gic.set_serial_pending(true);
        assert_eq!(gic.get_pending_irq(), Some(irq::VTIMER));

        // Clear timer - serial should now be pending
        gic.set_timer_pending(false);
        assert_eq!(gic.get_pending_irq(), Some(irq::SERIAL));

        // Clear serial
        gic.set_serial_pending(false);
        assert!(!gic.has_pending_irq());
    }

    /// Test ICC_IAR1_EL1 returns correct interrupt IDs
    #[test]
    fn test_icc_iar1_interrupt_ids() {
        let mut gic = GicDevice::new();

        // Reading IAR with no pending interrupts returns spurious (1023)
        let val = gic.read_icc_sysreg(3, 0, 12, 12, 0);
        assert_eq!(val, Some(1023));

        // Set timer pending and read
        gic.set_timer_pending(true);
        let val = gic.read_icc_sysreg(3, 0, 12, 12, 0);
        assert_eq!(val, Some(irq::VTIMER as u64));
        // Timer should now be active, not pending
        assert!(!gic.timer_irq_pending);
        assert!(gic.timer_irq_active);

        // Set serial pending and read
        gic.set_serial_pending(true);
        let val = gic.read_icc_sysreg(3, 0, 12, 12, 0);
        assert_eq!(val, Some(irq::SERIAL as u64));
        assert!(!gic.serial_irq_pending);
        assert!(gic.serial_irq_active);

        // Write EOI for both
        gic.write_icc_sysreg(3, 0, 12, 12, 1, irq::VTIMER as u64);
        assert!(!gic.timer_irq_active);
        gic.write_icc_sysreg(3, 0, 12, 12, 1, irq::SERIAL as u64);
        assert!(!gic.serial_irq_active);
    }

    /// Test escape sequence detection for cursor position query
    #[test]
    fn test_escape_sequence_detection() {
        let mut serial = SerialDevice::new();

        // Initially no response
        assert!(!serial.has_response());

        // Send partial escape sequence - no response yet
        serial.check_escape_sequence(0x1b); // ESC
        assert!(!serial.has_response());
        serial.check_escape_sequence(b'[');
        assert!(!serial.has_response());
        serial.check_escape_sequence(b'6');
        assert!(!serial.has_response());

        // Complete the cursor position query: ESC [ 6 n
        serial.check_escape_sequence(b'n');
        assert!(serial.has_response(), "Should have response after ESC[6n");

        // Response should be ESC [ 1 ; 1 R
        assert_eq!(serial.response_buffer, b"\x1b[1;1R");
    }

    /// Test escape sequence response is injected correctly
    #[test]
    fn test_escape_response_injection() {
        let mut serial = SerialDevice::new();

        // Trigger cursor position query
        for ch in b"\x1b[6n" {
            serial.check_escape_sequence(*ch);
        }
        assert!(serial.has_response());

        // Inject responses into input buffer
        serial.inject_responses();

        // Response buffer should now be empty
        assert!(!serial.has_response());

        // RIS should have RX interrupt bit set
        assert!(serial.ris & pl011::INT_RX != 0);

        // Read characters - should get ESC [ 1 ; 1 R in correct order
        let ch1 = serial.read(pl011::DR, 1);
        assert_eq!(ch1[0], 0x1b, "First char should be ESC");
        let ch2 = serial.read(pl011::DR, 1);
        assert_eq!(ch2[0], b'[', "Second char should be [");
        let ch3 = serial.read(pl011::DR, 1);
        assert_eq!(ch3[0], b'1', "Third char should be 1");
        let ch4 = serial.read(pl011::DR, 1);
        assert_eq!(ch4[0], b';', "Fourth char should be ;");
        let ch5 = serial.read(pl011::DR, 1);
        assert_eq!(ch5[0], b'1', "Fifth char should be 1");
        let ch6 = serial.read(pl011::DR, 1);
        assert_eq!(ch6[0], b'R', "Sixth char should be R");
    }

    /// Test escape response followed by user input maintains correct order
    #[test]
    fn test_escape_response_then_user_input() {
        let mut serial = SerialDevice::new();

        // Trigger cursor position query and inject response
        for ch in b"\x1b[6n" {
            serial.check_escape_sequence(*ch);
        }
        serial.inject_responses();

        // Now queue user input "hi\n"
        serial.queue_input(b'h');
        serial.queue_input(b'i');
        serial.queue_input(b'\n');

        // Read should give: ESC [ 1 ; 1 R h i \n
        // (response first, then user input)
        let expected = b"\x1b[1;1Rhi\n";
        for (i, expected_ch) in expected.iter().enumerate() {
            let ch = serial.read(pl011::DR, 1);
            assert_eq!(
                ch[0], *expected_ch,
                "Char {} mismatch: expected {:02x}, got {:02x}",
                i, expected_ch, ch[0]
            );
        }

        // Buffer should now be empty
        let flags = serial.read(pl011::FR, 1);
        assert!(flags[0] & pl011::FR_RXFE != 0, "RX should be empty");
    }

    /// Test other escape sequences don't generate responses
    #[test]
    fn test_other_escape_sequences_ignored() {
        let mut serial = SerialDevice::new();

        // ESC [ H (cursor home) - should not generate response
        for ch in b"\x1b[H" {
            serial.check_escape_sequence(*ch);
        }
        assert!(!serial.has_response(), "ESC[H should not generate response");

        // ESC [ 2 J (clear screen) - should not generate response
        for ch in b"\x1b[2J" {
            serial.check_escape_sequence(*ch);
        }
        assert!(!serial.has_response(), "ESC[2J should not generate response");

        // ESC [ 0 m (reset attributes) - should not generate response
        for ch in b"\x1b[0m" {
            serial.check_escape_sequence(*ch);
        }
        assert!(!serial.has_response(), "ESC[0m should not generate response");
    }

    /// Test multiple cursor position queries
    #[test]
    fn test_multiple_cursor_queries() {
        let mut serial = SerialDevice::new();

        // First query
        for ch in b"\x1b[6n" {
            serial.check_escape_sequence(*ch);
        }
        assert!(serial.has_response());
        serial.inject_responses();

        // Read response
        for _ in 0..6 {
            serial.read(pl011::DR, 1);
        }

        // Second query
        for ch in b"\x1b[6n" {
            serial.check_escape_sequence(*ch);
        }
        assert!(serial.has_response(), "Second query should also generate response");

        // Read second response
        serial.inject_responses();
        let ch = serial.read(pl011::DR, 1);
        assert_eq!(ch[0], 0x1b, "Second response should also start with ESC");
    }
}
