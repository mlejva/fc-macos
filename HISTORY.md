# Firecracker macOS Port - Development History

This document tracks the development history of porting Firecracker to macOS using Apple's Hypervisor.framework (HVF) for Apple Silicon.

## Project Goal

Boot a Linux microVM on macOS with interactive serial console using Apple's Hypervisor.framework.

**Target**: Apple Silicon (M1/M2/M3/M4) only - aarch64 architecture.

---

## Phase 1-3: HVF Backend Implementation (COMPLETED)

### What Was Built

Created a complete HVF backend in `src/vmm/src/hypervisor/hvf/`:

| File | Purpose |
|------|---------|
| `mod.rs` | Module exports |
| `sys.rs` | Raw FFI bindings to Hypervisor.framework |
| `vm.rs` | `HvfVm` - VM creation, memory mapping |
| `vcpu.rs` | `HvfVcpu` - vCPU creation, register access, run loop |
| `gic.rs` | `HvfGic` - Stub GIC for interrupt handling |
| `tests.rs` | Comprehensive test suite (26 tests) |

### Key Technical Details

1. **16KB Page Alignment**: Apple Silicon requires 16KB page alignment for memory mappings. The HVF backend handles this via `PAGE_SIZE` constant.

2. **Thread Affinity**: HVF vCPUs are bound to the thread that creates them. All vCPU operations must happen on the same thread.

3. **Memory Mapping**: Uses `hv_vm_map()` with flags for read/write/execute permissions.

4. **MMIO Exit Handling**: Parses ESR (Exception Syndrome Register) to extract:
   - Data abort cause (EC = 0x24 for data abort from lower EL)
   - Access size (SAS field)
   - Read vs write (WnR bit)
   - Register transfer (SRT field)

5. **Register Access**: Full ARM64 register support:
   - General purpose: X0-X28, FP, LR, SP, PC, CPSR
   - System registers: SCTLR_EL1, TCR_EL1, TTBR0/1_EL1, VBAR_EL1, etc.

### Tests Created

All 26 tests pass with hypervisor entitlement:
- VM creation/destruction
- Memory mapping (single and multiple regions)
- Memory protection changes
- vCPU creation (single and multiple)
- General register read/write
- System register read/write
- PC and CPSR manipulation
- MMIO read/write exit handling
- VTimer mask control
- GIC stub operations
- Full VM setup integration test
- Trait implementation tests

---

## Phase 4: Hypervisor Trait Abstraction (COMPLETED)

### What Was Built

Added traits in `src/vmm/src/hypervisor/mod.rs`:

```rust
pub trait VmTrait: Send + Sync + Sized {
    type Vcpu: VcpuTrait;
    fn create_vcpu(self: &Arc<Self>, index: u8) -> Result<Self::Vcpu, HypervisorError>;
    fn map_memory(&self, guest_addr: u64, host_addr: *mut u8, size: usize,
                  permissions: MemoryPermissions) -> Result<(), HypervisorError>;
    fn unmap_memory(&self, guest_addr: u64, size: usize) -> Result<(), HypervisorError>;
}

pub trait VcpuTrait: Send {
    fn run(&mut self) -> Result<VcpuExit, HypervisorError>;
    fn get_reg(&self, reg: Aarch64Reg) -> Result<u64, HypervisorError>;
    fn set_reg(&mut self, reg: Aarch64Reg, value: u64) -> Result<(), HypervisorError>;
    fn get_sys_reg(&self, reg: Aarch64SysReg) -> Result<u64, HypervisorError>;
    fn set_sys_reg(&mut self, reg: Aarch64SysReg, value: u64) -> Result<(), HypervisorError>;
}

pub trait InterruptController: Send + Sync {
    fn send_irq(&self, irq: u32) -> Result<(), HypervisorError>;
    fn set_irq_line(&self, irq: u32, level: bool) -> Result<(), HypervisorError>;
}
```

### Design Decision: Sized Bound on VmTrait

`VmTrait` has `Sized` bound because `create_vcpu` uses `&Arc<Self>`. This means:
- VmTrait is NOT dyn-compatible (cannot use `&dyn VmTrait`)
- VcpuTrait IS dyn-compatible (can use `&dyn VcpuTrait`)
- This is acceptable since we use static dispatch via conditional compilation

---

## Phase 5: vstate Layer Integration (ATTEMPTED - ABANDONED)

### What Was Attempted

Tried to integrate HVF into the existing vstate layer:

1. Created `src/vmm/src/vstate/hvf_vm.rs` - Wrapper around HvfVm
2. Created `src/vmm/src/vstate/hvf_vcpu.rs` - Wrapper around HvfVcpu
3. Modified `src/vmm/src/vstate/mod.rs` - Added macOS module declarations
4. Modified `src/vmm/src/lib.rs` - Added macOS exports

### Why It Failed

The existing VMM has deep KVM dependencies that couldn't be easily abstracted:

1. **KVM-specific types everywhere**: `VmFd`, `VcpuFd`, `DeviceFd` from kvm-ioctls crate
2. **irqfd/ioeventfd**: Linux-specific eventfd mechanisms for interrupt delivery
3. **Device manager**: Assumes KVM device model
4. **Snapshot/restore**: Uses KVM-specific state serialization
5. **API server**: Deeply integrated with KVM operations

### Files That Were Modified (Later Reverted/Simplified)

- `src/vmm/src/arch/aarch64/mod.rs` - Added cfg attributes to exclude KVM modules
- `src/vmm/src/arch/mod.rs` - Added macOS-specific exports
- `src/vmm/src/lib.rs` - Attempted complex conditional compilation

### Lesson Learned

**Don't try to retrofit HVF into KVM-centric code.** The architectures are too different:
- KVM: ioctl-based, eventfd for async notification
- HVF: Direct function calls, polling-based

---

## Phase 5 (Revised): Standalone macOS Binary (COMPLETED)

### What Was Built

Created a separate, standalone binary: `src/firecracker-macos/`

| File | Purpose |
|------|---------|
| `Cargo.toml` | Package definition, dependencies |
| `src/main.rs` | Complete standalone VMM for macOS |

### Architecture

The standalone binary bypasses the complex VMM layer entirely:

```
firecracker-macos binary
    │
    ├── Guest memory allocation (mmap)
    ├── Kernel loading (linux-loader crate)
    ├── FDT generation (vm-fdt crate)
    ├── HVF VM/vCPU creation (vmm crate's HVF backend)
    ├── Boot register setup
    └── vCPU run loop with MMIO handling
```

### Key Components

1. **Memory Layout** (ARM64 conventions):
   ```rust
   DRAM_MEM_START = 0x8000_0000  // 2GB
   KERNEL_START   = 0x8008_0000  // 2GB + 512KB
   FDT_MAX_SIZE   = 0x20_0000    // 2MB
   SERIAL_ADDR    = 0x0900_0000  // MMIO space
   ```

2. **FDT Generation**: Creates device tree with:
   - Root node with address/size cells
   - Memory node
   - Chosen node (bootargs, stdout-path)
   - CPUs node
   - Timer node (armv8-timer)
   - PSCI node
   - PL011 serial node

3. **Boot Register Setup**:
   ```rust
   CPSR = 0x3c5  // EL1h with DAIF masked
   PC   = kernel_entry_point
   X0   = fdt_address
   X1-X3 = 0
   ```

4. **Run Loop**: Handles vCPU exits:
   - MMIO Write to serial → print to stdout
   - MMIO Read → return 0
   - Exception → log and continue
   - Unknown → error

### Dependencies

```toml
vmm = { path = "../vmm" }
vm-memory = { version = "0.17.1", features = ["backend-mmap", "backend-bitmap"] }
vm-fdt = "0.3.0"
linux-loader = "0.13.2"
log = "0.4.22"
env_logger = "0.11"
clap = { version = "4.5", features = ["derive"] }
libc = "0.2.178"
```

---

## Bugs Fixed and Lessons Learned

### Bug 1: vm-memory Version Mismatch

**Problem**: `firecracker-macos` used vm-memory 0.16.1, but vmm used 0.17.1, causing type incompatibilities.

**Solution**: Updated `firecracker-macos/Cargo.toml` to use vm-memory 0.17.1.

**Lesson**: Always check dependency versions match across workspace members.

### Bug 2: MmapRegion::build_raw Argument Count

**Problem**: `MmapRegion::build_raw` takes 4 arguments in vm-memory 0.17.1, not 3.

**Error**:
```
error[E0061]: this function takes 4 arguments but 3 arguments were supplied
```

**Solution**: Added `libc::MAP_SHARED` as 4th parameter.

### Bug 3: GuestRegionMmap::new Returns Option

**Problem**: `GuestRegionMmap::new` returns `Option`, not `Result`.

**Error**:
```
error[E0599]: no method named `map_err` found for enum `Option`
```

**Solution**: Use `.ok_or("error message")` instead of `.map_err()`.

### Bug 4: FDT InvalidString Error

**Problem**: FDT generation failed with `InvalidString` error.

**Cause**: Used embedded null byte in string:
```rust
fdt.property_string("compatible", "arm,pl011\0arm,primecell")?;
```

**Solution**: Use `property_string_list` for multiple compatible strings:
```rust
fdt.property_string_list("compatible", vec!["arm,pl011".into(), "arm,primecell".into()])?;
```

**Lesson**: FDT string properties cannot contain null bytes. Use string list for multiple values.

### Bug 5: VmTrait Not Dyn-Compatible

**Problem**: Test tried to use `&dyn VmTrait` but VmTrait has `Sized` bound.

**Error**:
```
error[E0038]: the trait `VmTrait` is not dyn compatible
```

**Solution**: Removed dynamic dispatch test for VmTrait, kept it for VcpuTrait (which is dyn-compatible).

**Lesson**: Traits with `Sized` bound or `self: &Arc<Self>` methods cannot be used with `dyn`.

---

## Current State

### What Works

1. **HVF Backend**: Complete, 26 tests passing
2. **Trait Abstraction**: VmTrait, VcpuTrait, InterruptController defined
3. **Standalone Binary**: Compiles, can be signed
4. **FDT Generation**: Creates valid ARM64 device tree
5. **Kernel Loading**: Uses linux-loader for PE/Image formats

### Test Results

| Component | Tests | Status |
|-----------|-------|--------|
| HVF Backend | 26 | ✅ All pass |
| firecracker-macos | 5 | ✅ All pass |
| **Total** | **31** | ✅ |

### Build and Sign Commands

```bash
# Build
cargo build --package firecracker-macos

# Sign for hypervisor access
codesign --sign - --force --entitlements=entitlements.plist \
    target/debug/firecracker-macos

# Run (requires ARM64 Linux kernel)
./target/debug/firecracker-macos --kernel /path/to/Image --mem-size 128
```

### Entitlements Required

`entitlements.plist`:
```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "...">
<plist version="1.0">
<dict>
    <key>com.apple.security.hypervisor</key>
    <true/>
</dict>
</plist>
```

---

## Phase 6: GIC Emulation and Interrupt Handling (COMPLETED)

### The Problem

Linux kernel was crashing before earlycon setup with PSCI_SYSTEM_RESET. Investigation revealed:
1. Kernel needed GIC (Generic Interrupt Controller) to be present
2. Timer interrupts weren't being delivered
3. ICC_* system register traps weren't being handled

### What Was Built

#### GICv3 MMIO Emulation

Added distributor and redistributor emulation:

```rust
mod gic {
    pub const DIST_BASE: u64 = 0x0800_0000;    // 64KB distributor
    pub const REDIST_BASE: u64 = 0x080A_0000;  // 128KB redistributor
}
```

**Distributor Registers** (`gicd::*`):
- CTLR (control)
- TYPER (type - reports 32 SPIs, 1 CPU)
- IIDR (implementer ID - reports ARM GICv3)
- PIDR2 (peripheral ID - GICv3 architecture)

**Redistributor Registers** (`gicr::*`):
- CTLR, IIDR, TYPER, WAKER, PIDR2
- TYPER returns `Last=1` to indicate single redistributor

#### GIC CPU Interface (System Register Traps)

Implemented ICC_* register trapping for EC=0x18:

| Register | Encoding | Purpose |
|----------|----------|---------|
| ICC_PMR_EL1 | S3_0_C4_C6_0 | Priority Mask |
| ICC_IAR1_EL1 | S3_0_C12_C12_0 | Interrupt Acknowledge (returns IRQ ID) |
| ICC_EOIR1_EL1 | S3_0_C12_C12_1 | End of Interrupt |
| ICC_HPPIR1_EL1 | S3_0_C12_C12_2 | Highest Priority Pending |
| ICC_BPR1_EL1 | S3_0_C12_C12_3 | Binary Point |
| ICC_CTLR_EL1 | S3_0_C12_C12_4 | Control |
| ICC_SRE_EL1 | S3_0_C12_C12_5 | System Register Enable (returns 0x7) |
| ICC_IGRPEN1_EL1 | S3_0_C12_C12_7 | Group 1 Interrupt Enable |

#### Timer Interrupt Injection

Added VTimerActivated handling:

```rust
VcpuExit::VTimerActivated => {
    gic.set_timer_pending(true);  // Mark IRQ 27 pending
    vcpu.set_pending_irq(true);   // Inject IRQ signal
}
```

When guest reads ICC_IAR1_EL1:
- If timer pending → return 27 (virtual timer INTID)
- Otherwise → return 1023 (spurious)

### Critical Discovery: HVF Direction Bit Inversion

**The Bug**: System register traps for MRS (read) showed direction=1 (write) in syndrome.

**Investigation**:
- Guest instruction: `mrs x1, S3_0_C12_C12_0` (ICC_IAR1_EL1 read)
- Syndrome bit 0 = 1 (should mean write per ARM spec)
- But the actual instruction is MRS (read)!

**Solution**: HVF inverts the direction bit compared to ARM spec:

```rust
// HVF direction bit is inverted!
let is_write = (iss & 1) != 0;
let is_read = is_write;  // Invert interpretation
```

This was confirmed by testing with a bare-metal timer interrupt test that:
1. Enables virtual timer
2. Waits for VTimerActivated exit
3. Reads ICC_IAR1_EL1 to acknowledge
4. Verifies interrupt ID = 27

### FDT Updates for GIC

Added GICv3 node to device tree:

```rust
let gic_node = fdt.begin_node(&format!("intc@{:x}", gic::DIST_BASE))?;
fdt.property_string("compatible", "arm,gic-v3")?;
fdt.property_null("interrupt-controller")?;
fdt.property_u32("#interrupt-cells", 3)?;
fdt.property_u32("phandle", 1)?;
fdt.property_array_u64("reg", &[DIST_BASE, DIST_SIZE, REDIST_BASE, REDIST_SIZE])?;
```

Timer node with interrupts:

```rust
fdt.property_array_u32("interrupts", &[
    1, 13, 4,  // Secure physical timer (PPI 13)
    1, 14, 4,  // Non-secure physical timer (PPI 14)
    1, 11, 4,  // Virtual timer (PPI 11) - INTID 27
    1, 10, 4,  // Hypervisor timer (PPI 10)
])?;
```

### Approaches That Didn't Work

1. **Standard ARM ISS decoding**: The bit positions seemed correct but direction was inverted
2. **Assuming spurious interrupts**: Returning 1023 for ICC_IAR1_EL1 caused kernel to spin
3. **Not setting timer pending in GIC state**: IRQ was injected but ID wasn't tracked

---

## Phase 7: Linux Kernel Boot (COMPLETED - SUCCESS!)

### The Achievement

Successfully booted Ubuntu 22.04 kernel (5.15.0-164-generic) on macOS using HVF!

### Test Setup

```bash
./firecracker-macos \
    --kernel /tmp/vmlinux.extracted \
    --initrd /tmp/initramfs.img \
    --mem-size-mib 256 \
    --cmdline "console=ttyAMA0 earlycon=pl011,mmio,0x09000000 rdinit=/init"
```

### Boot Log Highlights

```
[    0.000000] Booting Linux on physical CPU 0x0000000000 [0x610f0000]
[    0.000000] Linux version 5.15.0-164-generic
[    0.000000] Machine model: linux,dummy-virt
[    0.000000] earlycon: pl11 at MMIO 0x0000000009000000 (options '')
[    0.000000] printk: bootconsole [pl11] enabled
[    0.000000] psci: PSCIv1.1 detected in firmware.
[    0.000000] psci: Using standard PSCI v0.2 function IDs
... (full kernel initialization) ...
[    0.097521] Freeing unused kernel memory: 9664K
[    0.098132] Run /init as init process
```

### What Works

1. **Full kernel boot**: All kernel subsystems initialize
2. **earlycon output**: Serial console works from early boot
3. **PSCI detection**: PSCIv1.1 detected, all functions work
4. **Memory setup**: NUMA faking, zones, CMA all work
5. **Device drivers**: USB, DM, networking stacks load
6. **initramfs**: Loads Alpine Linux minirootfs
7. **init execution**: Kernel runs /init from initramfs

### Remaining Issue: /dev/console

The kernel prints "Warning: unable to open an initial console" because /dev/console doesn't exist in initramfs before init runs. This is a userspace issue, not VMM:

- devtmpfs isn't mounted until init runs
- init script tries to use /dev/console before it exists
- Shell exits with error, kernel panics

**Fix**: Pre-create /dev/console in initramfs (requires root), or use init that doesn't need console.

---

## Summary of Approaches That Didn't Work

### 1. Integrating HVF into Existing VMM

**Attempt**: Modify vstate layer to support both KVM and HVF.

**Why it failed**:
- KVM types (VmFd, VcpuFd) pervasive throughout
- irqfd/ioeventfd have no HVF equivalent
- Device manager assumes KVM model
- Would require rewriting most of VMM

**Lesson**: Don't retrofit - create standalone binary.

### 2. Standard ARM ISS Decoding for System Register Traps

**Attempt**: Decode MSR/MRS traps using ARM spec bit positions.

**Why it failed**:
- HVF inverts the direction bit
- CRn extraction was sometimes wrong
- Syndrome format differs from ARM documentation

**Lesson**: HVF has its own quirks. Trust empirical testing over docs.

### 3. Ignoring GIC Requirements

**Attempt**: Boot kernel without GIC emulation.

**Why it failed**:
- Kernel probes GIC registers during early boot
- Timer interrupts never delivered
- Kernel crashes without interrupt controller

**Lesson**: Even minimal GIC emulation is required.

### 4. Using linux-loader for All Kernel Formats

**Attempt**: Use linux-loader's PE loader for all kernels.

**Why it partially worked**: PE loader works for Image.gz kernels but:
- Some kernels are raw binaries
- Had to add fallback to raw binary loading

**Lesson**: Support multiple kernel formats with fallbacks.

### 5. Relying on earlycon for Debug Output

**Attempt**: Use earlycon to see why kernel crashes.

**Why it failed initially**:
- Kernel crashed before earlycon setup
- No output meant no visibility into failure

**Lesson**: Create minimal test binaries to verify each component.

---

## Phase 8: Interactive Shell Support (COMPLETED)

### The Problem (Part 1: Serial Interrupts)

Serial console was output-only. The guest couldn't receive keyboard input because:
1. PL011 interrupt registers (RIS, MIS, IMSC, ICR) weren't implemented
2. GIC didn't track serial interrupts (SPI 1 = IRQ 33)
3. No interrupt was raised when data arrived in serial RX buffer

### What Was Built (Part 1)

#### PL011 Interrupt Registers

Added full interrupt support to SerialDevice:

```rust
mod pl011 {
    pub const IMSC: u64 = 0x38;  // Interrupt Mask Set/Clear
    pub const RIS: u64 = 0x3C;   // Raw Interrupt Status
    pub const MIS: u64 = 0x40;   // Masked Interrupt Status
    pub const ICR: u64 = 0x44;   // Interrupt Clear

    pub const INT_RX: u16 = 0x10;  // Receive interrupt
}
```

- `queue_input()` now sets INT_RX in RIS
- Reading DR clears INT_RX when buffer empties
- Writing ICR clears specified interrupt bits
- `has_pending_interrupt()` returns `(RIS & IMSC) != 0`

#### GIC Serial Interrupt Support

Added serial interrupt tracking to GicDevice:

```rust
mod irq {
    pub const VTIMER: u32 = 27;  // Virtual timer (PPI 11)
    pub const SERIAL: u32 = 33;  // Serial (SPI 1)
}
```

- `set_serial_pending()` marks serial interrupt pending
- `get_pending_irq()` returns highest priority interrupt
- ICC_IAR1_EL1 read returns 33 when serial interrupt pending
- ICC_EOIR1_EL1 write clears serial_irq_active

### The Problem (Part 2: Shell Not Executing Commands)

After implementing serial interrupts, a deeper problem emerged:
- Input was being received by the shell (characters echoed back)
- Commands were not executing (no output from `echo hello`)

Investigation revealed the BusyBox shell sends a cursor position query escape sequence `ESC [ 6 n` during initialization and waits for a response.

### What Was Built (Part 2)

#### PL011 AMBA Driver Issue

Initial implementation used `arm,pl011` + `arm,primecell` which requires AMBA bus probing. This failed with error -19 (ENODEV) because:
- AMBA PL011 driver requires clock-names and clocks properties
- Even with clocks, probing failed due to complex AMBA bus requirements

**Solution**: Changed to `arm,sbsa-uart` (SBSA = Server Base System Architecture):
```rust
fdt.property_string("compatible", "arm,sbsa-uart")?;
```

SBSA UART is a simplified PL011 designed for virtualization - no clock dependencies, probes as platform device.

#### Terminal Escape Sequence Handling

The shell sends `ESC [ 6 n` (cursor position query) and waits for response. Without a response, the shell's line editor was in a confused state.

**Solution**: Detect escape sequences in serial TX and auto-respond:

```rust
fn check_escape_sequence(&mut self, ch: u8) {
    // Track ESC [ 6 n sequence
    if self.escape_buffer == b"\x1b[6n" {
        // Respond with cursor at position (1,1)
        self.response_buffer.extend_from_slice(b"\x1b[1;1R");
    }
}

fn inject_responses(&mut self) {
    // Add response to input buffer for guest to read
    for ch in self.response_buffer.drain(..) {
        self.input_buffer.insert(0, ch);
    }
    self.ris |= pl011::INT_RX;
}
```

#### Interrupt Injection Flow

1. User types character on host stdin
2. Character queued to SerialDevice, RIS set
3. If IMSC has RX bit enabled, GIC serial_irq_pending set
4. `vcpu.set_pending_irq(true)` injects IRQ to vCPU
5. Guest handles interrupt, reads ICC_IAR1_EL1 → returns 33
6. Guest reads MIS to see which serial interrupt
7. Guest reads DR to get character
8. Guest writes ICR to clear interrupt
9. Guest writes ICC_EOIR1_EL1 to end interrupt

### What Didn't Work

1. **AMBA PL011 (`arm,pl011` + `arm,primecell`)**: Driver probe failed with -19 (ENODEV)
   - Required clock dependencies
   - Complex AMBA bus initialization
   - Changed to SBSA UART which is simpler

2. **Not responding to escape sequences**: Shell waited indefinitely for cursor position response
   - BusyBox ash sends ESC[6n during line editor init
   - Without response, shell didn't execute commands
   - Fixed by detecting and responding to ESC[6n

3. **Wrong response buffer order**: Initial implementation used `.rev()` iterator which reversed the response
   - Guest read `R1;1[\x1b` instead of `\x1b[1;1R`
   - Fixed by removing `.rev()` - insert order matches read order due to FIFO semantics

### Tests Added

**Unit Tests** (in `src/firecracker-macos/src/main.rs`):
```rust
test_serial_interrupts()           // RIS/MIS/IMSC register behavior
test_gic_interrupt_priority()      // Timer vs serial priority
test_icc_iar1_interrupt_ids()      // Correct IRQ IDs returned
test_escape_sequence_detection()   // ESC[6n detected correctly
test_escape_response_injection()   // Response ESC[1;1R injected
test_escape_response_then_user_input() // Response before user input
test_other_escape_sequences_ignored()  // Only ESC[6n triggers response
test_multiple_cursor_queries()     // Multiple queries work
```

**End-to-End Test** (`tests/test_interactive_shell.sh`):
- Boots VM with initramfs
- Sends multiple shell commands
- Verifies: kernel boot, UART driver, init, banner, prompt, echo, pwd, ls, uname

### Interactive Shell Working

```
~ # echo HELLO_WORLD
HELLO_WORLD
~ # ls /
bin    etc    init   media  opt    root   sbin   sys    usr
dev    home   lib    mnt    proc   run    srv    tmp    var
~ # pwd
/
~ # uname -a
Linux (none) 5.15.0-164-generic #174-Ubuntu SMP aarch64 Linux
~ #
```

---

## Phase 9: Documentation & Polish (COMPLETED)

### Documentation Consolidation

The project had multiple overlapping documentation files causing confusion:
- `README.md` (root) - Original Firecracker README, Linux-focused
- `MACOS_BUILD.md` (root) - Outdated macOS build instructions with wrong paths
- `src/firecracker-macos/README.md` - Detailed macOS port documentation

**Solution**:
1. Deleted `MACOS_BUILD.md` (outdated, referenced wrong paths like `target/aarch64-apple-darwin/`)
2. Added "macOS Port (Experimental)" section to main `README.md` with link to detailed docs
3. Kept `src/firecracker-macos/README.md` as the primary macOS documentation

### macOS-Specific Fixes

#### zcat vs gunzip

**Problem**: macOS `zcat` expects `.Z` extension, fails on `.gz` files:
```bash
zcat /tmp/initramfs.img  # Fails: "can't stat: /tmp/initramfs.img.Z"
```

**Solution**: Use `gunzip -c` instead:
```bash
gunzip -c /tmp/vmlinuz > /tmp/vmlinux.extracted
```

#### Robust initramfs Creation

**Problem**: Device nodes weren't being created properly, causing "Console shell not available" error.

**Solution**: More robust initramfs creation script:
```bash
# Clean start
rm -rf /tmp/initramfs
mkdir -p /tmp/initramfs && cd /tmp/initramfs

# Remove existing nodes before mknod
sudo rm -f dev/console dev/ttyAMA0
sudo mknod dev/console c 5 1
sudo mknod dev/ttyAMA0 c 204 64
sudo chmod 666 dev/console dev/ttyAMA0

# Verify nodes are in the image
gunzip -c /tmp/initramfs.img | cpio -t 2>/dev/null | grep -E "dev/(console|ttyAMA0)"
```

### Verbose Logging Flag

**Problem**: GIC interrupt debug logs (ICC_IAR1_EL1, ICC_EOIR1_EL1) were always printed, cluttering the interactive shell:
```
~ # [2026-01-04T11:25:03Z INFO  firecracker_macos] SysReg trap: iss=0x303019 MRS/read...
```

**Solution**: Added `--verbose` flag:
```rust
#[arg(short, long)]
verbose: bool,

// Default to warn, info only with --verbose
let log_level = if args.verbose { "info" } else { "warn" };
env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(log_level)).init();
```

Now:
- Default: Clean output, only warnings/errors shown
- `--verbose`: Shows GIC/interrupt handling details for debugging

### Tests Added

**Unit Tests** (5 new, 15 total in firecracker-macos):
- `test_escape_sequence_detection()` - ESC[6n detection
- `test_escape_response_injection()` - ESC[1;1R response
- `test_escape_response_then_user_input()` - Response ordering
- `test_other_escape_sequences_ignored()` - Only ESC[6n triggers
- `test_multiple_cursor_queries()` - Multiple queries work

**End-to-End Test** (`tests/test_interactive_shell.sh`):
- Boots VM, sends shell commands, verifies 10 checkpoints
- macOS-compatible timeout (no `timeout` command on macOS)

### What Didn't Work

1. **Using `zcat` on macOS**: Different behavior than Linux, expects `.Z` extension
2. **Assuming mknod succeeds silently**: Need explicit rm before mknod, and verification step
3. **Default INFO logging**: Too noisy for interactive use, needed quiet default

---

## What Works (Final State)

| Component | Status |
|-----------|--------|
| HVF Backend | ✅ Complete, 26 tests passing |
| Standalone VMM | ✅ Boots Linux kernel |
| Memory Mapping | ✅ 16KB aligned, up to 256MB tested |
| MMIO Handling | ✅ Serial, GIC distributor/redistributor |
| PSCI | ✅ VERSION, FEATURES, CPU ops, SYSTEM_RESET |
| System Register Traps | ✅ ICC_* registers for GIC CPU interface |
| Timer Interrupts | ✅ VTimerActivated → IRQ injection |
| Serial Interrupts | ✅ RX interrupt injection on input |
| GIC Emulation | ✅ GICv3 with timer + serial interrupts |
| FDT Generation | ✅ Full device tree with GIC, timer, serial |
| Kernel Boot | ✅ Ubuntu 5.15 kernel boots fully |
| initramfs | ✅ Alpine Linux rootfs loads |
| Interactive Shell | ✅ Works with proper initramfs setup |

## What Doesn't Work Yet

| Component | Status | Notes |
|-----------|--------|-------|
| Multiple vCPUs | ❌ | Not implemented |
| Virtio Devices | ❌ | Not implemented |
| Block/Network I/O | ❌ | Not implemented |
| Snapshotting | ❌ | HVF may not support |

---

## File Structure

```
src/
├── vmm/src/
│   ├── hypervisor/
│   │   ├── mod.rs          # Traits: VmTrait, VcpuTrait, InterruptController
│   │   └── hvf/
│   │       ├── mod.rs      # Module exports
│   │       ├── sys.rs      # FFI bindings to Hypervisor.framework
│   │       ├── vm.rs       # HvfVm implementation
│   │       ├── vcpu.rs     # HvfVcpu implementation
│   │       ├── gic.rs      # HvfGic stub
│   │       └── tests.rs    # 26 unit tests
│   ├── arch/
│   │   ├── mod.rs          # Conditional exports for macOS
│   │   └── aarch64/
│   │       └── mod.rs      # Conditional compilation for KVM modules
│   └── lib.rs              # macOS exports
│
└── firecracker-macos/
    ├── Cargo.toml          # Package definition
    ├── src/
    │   └── main.rs         # Standalone macOS VMM (15 unit tests)
    └── tests/
        └── test_interactive_shell.sh  # End-to-end test (10 checks)
```

---

## Key Decisions Log

| Decision | Rationale |
|----------|-----------|
| Standalone binary instead of integration | KVM dependencies too deep to abstract |
| VmTrait has Sized bound | Needed for `&Arc<Self>` in create_vcpu |
| Use linux-loader crate | Already handles PE and Image formats |
| Use vm-fdt crate | Standard FDT generation, same as upstream |
| 16KB page alignment | Required by Apple Silicon |
| Polling-based run loop | HVF has no irqfd equivalent |
| Default log level = warn | GIC debug logs too noisy for interactive use |
| gunzip -c instead of zcat | macOS zcat expects .Z extension |

---

*Last updated: January 2026*
