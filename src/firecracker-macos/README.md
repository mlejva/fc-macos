# Firecracker macOS Port

A standalone microVM implementation for macOS using Apple's Hypervisor.framework (HVF) on Apple Silicon.

## Prerequisites

- macOS on Apple Silicon (M1/M2/M3/M4)
- Rust toolchain
- ARM64 Linux kernel
- initramfs image

## Running the MicroVM

If you already have the binary built/signed and kernel/initramfs ready, run from the **repository root**:

```bash
cd /path/to/firecracker

./build/cargo_target/debug/firecracker-macos \
    --kernel /tmp/vmlinux.extracted \
    --initrd /tmp/initramfs.img \
    --mem-size-mib 256 \
    --cmdline "console=ttyAMA0 earlycon=pl011,mmio,0x09000000 rdinit=/init"
```

This boots a Linux microVM and drops you into an interactive BusyBox shell:

```
======================================
SUCCESS! Linux booted on macOS HVF!
Welcome to Alpine Linux
======================================

~ # echo hello
hello
~ # uname -m
aarch64
~ #
```

Press `Ctrl+C` three times to exit the VM and return to host shell.

---

## Quick Start

All commands should be run from the **repository root directory**:

```bash
cd /path/to/firecracker
```

### 1. Build

```bash
cargo build --package firecracker-macos
```

### 2. Sign

The binary requires the hypervisor entitlement to use Hypervisor.framework:

```bash
codesign --sign - --force --entitlements=entitlements.plist \
    build/cargo_target/debug/firecracker-macos
```

### 3. Get a Kernel

Download an ARM64 Linux kernel:

```bash
# Download Ubuntu 22.04 kernel
curl -L -o /tmp/vmlinuz \
    "https://cloud-images.ubuntu.com/jammy/current/unpacked/jammy-server-cloudimg-arm64-vmlinuz-generic"

# Extract if compressed (vmlinuz is usually gzip compressed)
file /tmp/vmlinuz

# If gzip compressed, extract (use gunzip -c on macOS, not zcat):
gunzip -c /tmp/vmlinuz > /tmp/vmlinux.extracted 2>/dev/null || cp /tmp/vmlinuz /tmp/vmlinux.extracted
```

### 4. Create an initramfs

Create a minimal Alpine Linux initramfs with interactive shell support:

```bash
# Download Alpine minirootfs
curl -L -o /tmp/alpine.tar.gz \
    "https://dl-cdn.alpinelinux.org/alpine/v3.19/releases/aarch64/alpine-minirootfs-3.19.0-aarch64.tar.gz"

# Create initramfs directory (clean start)
rm -rf /tmp/initramfs
mkdir -p /tmp/initramfs
cd /tmp/initramfs
tar xzf /tmp/alpine.tar.gz

# Create device nodes (required for interactive shell)
mkdir -p dev
sudo rm -f dev/console dev/ttyAMA0
sudo mknod dev/console c 5 1
sudo mknod dev/ttyAMA0 c 204 64
sudo chmod 666 dev/console dev/ttyAMA0

# Create init script
cat > init << 'EOF'
#!/bin/sh
mount -t devtmpfs devtmpfs /dev 2>/dev/null || true
mount -t proc proc /proc
mount -t sysfs sysfs /sys

echo
echo "======================================"
echo "SUCCESS! Linux booted on macOS HVF!"
echo "Welcome to Alpine Linux"
echo "======================================"
echo

# Start interactive shell on console
exec setsid sh -c 'exec sh </dev/ttyAMA0 >/dev/ttyAMA0 2>&1'
EOF
chmod +x init

# Create initramfs image
find . | cpio -o -H newc 2>/dev/null | gzip > /tmp/initramfs.img

# Verify device nodes are included
gunzip -c /tmp/initramfs.img | cpio -t 2>/dev/null | grep -E "dev/(console|ttyAMA0)"
```

**Note:** The `sudo mknod` commands require root privileges. The `/dev/console`
and `/dev/ttyAMA0` devices are needed for the interactive shell to work properly.
The verification step should show both `dev/console` and `dev/ttyAMA0`.

### 5. Run

From the **repository root directory**:

```bash
./build/cargo_target/debug/firecracker-macos \
    --kernel /tmp/vmlinux.extracted \
    --initrd /tmp/initramfs.img \
    --mem-size-mib 256 \
    --cmdline "console=ttyAMA0 earlycon=pl011,mmio,0x09000000 rdinit=/init"
```

## Command-line Options

| Option | Description | Default |
|--------|-------------|---------|
| `--kernel` | Path to ARM64 Linux kernel | Required |
| `--initrd` | Path to initramfs image | Optional |
| `--mem-size-mib` | Guest memory in MiB | 128 |
| `--cmdline` | Kernel command line | (minimal) |
| `--verbose` | Enable verbose logging (GIC/interrupt debug) | Off |

## Expected Output

```
[    0.000000] Booting Linux on physical CPU 0x0000000000 [0x610f0000]
[    0.000000] Linux version 5.15.0-xxx-generic ...
[    0.000000] earlycon: pl11 at MMIO 0x0000000009000000
[    0.000000] printk: bootconsole [pl11] enabled
...
[    0.037930] 9000000.uart: ttyAMA0 at MMIO 0x9000000 (irq = 13) is a SBSA
...
[    0.098132] Run /init as init process

======================================
SUCCESS! Linux booted on macOS HVF!
Welcome to Alpine Linux
======================================

~ # echo hello
hello
~ # ls /
bin    etc    init   media  opt    root   sbin   sys    usr
dev    home   lib    mnt    proc   run    srv    tmp    var
~ # uname -a
Linux (none) 5.15.0-164-generic #174-Ubuntu SMP aarch64 Linux
~ #
```

The interactive shell supports:
- Command execution with output
- Colored terminal output (ls colors, etc.)
- Multiple commands in sequence
- Standard Unix commands via BusyBox

### Proving it's a VM

```bash
~ # uname -a          # Shows Linux/aarch64 running on your Mac!
~ # dmesg | head -20  # Shows kernel boot with HVF/SBSA UART messages
~ # cat /proc/cpuinfo # Shows single virtual CPU
```

### Exiting the VM

Press **Ctrl+C three times** to exit and return to the host shell:
```
~ # ^C
[Host] Press Ctrl+C 2 more times to exit
^C^C
[Host] Received 3x Ctrl+C, exiting...
```

## Architecture

```
+-------------------------------------+
|       firecracker-macos binary      |
+-------------------------------------+
|  Guest Memory    |  Device Emulation|
|  (mmap)          |  - SBSA UART     |
|                  |  - GICv3         |
|                  |  - PSCI          |
+-------------------------------------+
|         HVF Backend (vmm crate)     |
|  - HvfVm: VM creation, memory map   |
|  - HvfVcpu: vCPU run loop, regs     |
+-------------------------------------+
|      Apple Hypervisor.framework     |
+-------------------------------------+
```

## What Works

- Single vCPU ARM64 guest
- Up to 256MB guest memory (tested)
- SBSA UART serial console with bidirectional I/O
- GICv3 interrupt controller (timer + serial interrupts)
- ARM virtual timer interrupts
- Serial RX interrupts for interactive input
- Terminal escape sequence handling (cursor position queries)
- PSCI for power management
- Linux kernel boot with initramfs
- **Full interactive shell** with command execution and output

---

## Comparison with Original Firecracker

This macOS port is a proof-of-concept. The tables below show implementation status vs full Linux Firecracker.

### Full Feature Comparison

| Feature | Linux Firecracker | macOS Port | Status |
|---------|-------------------|------------|--------|
| **Compute** |
| Single vCPU | ✅ | ✅ | Done |
| Multiple vCPUs (up to 32) | ✅ | ❌ | Missing |
| CPU templates (T2, C3, T2S) | ✅ | ❌ | Missing |
| **Memory** |
| Guest RAM (configurable) | ✅ | ✅ (256MB tested) | Done |
| Memory hotplug | ✅ | ❌ | Missing |
| Memory ballooning | ✅ | ❌ | Missing |
| Hugepages (2MB/1GB) | ✅ | ❌ | N/A (Apple 16KB) |
| Dirty page tracking | ✅ | ❌ | Missing |
| **Storage** |
| VirtIO block | ✅ | ❌ | **Critical** |
| Multiple block devices | ✅ | ❌ | Missing |
| Block rate limiting | ✅ | ❌ | Missing |
| Read-only drives | ✅ | ❌ | Missing |
| **Networking** |
| VirtIO net | ✅ | ❌ | **Critical** |
| Multiple NICs | ✅ | ❌ | Missing |
| TAP backend | ✅ | ❌ | Missing |
| Network rate limiting | ✅ | ❌ | Missing |
| **Serial Console** |
| UART output | ✅ | ✅ | Done |
| UART input | ✅ | ✅ | Done |
| Interactive shell | ✅ | ✅ | Done |
| **Interrupts** |
| GIC (ARM) | ✅ | ✅ (emulated) | Done |
| Timer interrupts | ✅ | ✅ | Done |
| Device interrupts | ✅ (irqfd) | ✅ (polled) | Done (different) |
| **Boot** |
| Kernel loading | ✅ | ✅ | Done |
| initrd/initramfs | ✅ | ✅ | Done |
| Device tree (ARM) | ✅ | ✅ | Done |
| Custom cmdline | ✅ | ✅ | Done |
| **Other Devices** |
| VirtIO vsock | ✅ | ❌ | Missing |
| VirtIO RNG (entropy) | ✅ | ❌ | Missing |
| Persistent memory (pmem) | ✅ | ❌ | Missing |
| **API & Control** |
| REST API server | ✅ | ❌ | **Critical** |
| Unix socket API | ✅ | ❌ | Missing |
| MMDS (metadata service) | ✅ | ❌ | Missing |
| **Snapshots** |
| Save state | ✅ | ❌ | Missing |
| Restore state | ✅ | ❌ | Missing |
| **Security** |
| Jailer (sandbox) | ✅ | ❌ | Missing |
| Seccomp filters | ✅ | ❌ | N/A (macOS) |
| **Observability** |
| Structured logging | ✅ | ❌ | Missing |
| Prometheus metrics | ✅ | ❌ | Missing |

### Implementation Progress Summary

| Category | Done | Missing | Notes |
|----------|------|---------|-------|
| Compute | 1/3 | Multi-vCPU, CPU templates | |
| Memory | 1/4 | Hotplug, balloon, dirty tracking | |
| Storage | 0/4 | **All - Critical** | Blocks real workloads |
| Network | 0/4 | **All - Critical** | No connectivity |
| Console | 3/3 | - | Complete |
| Interrupts | 3/3 | - | Complete |
| Boot | 4/4 | - | Complete |
| Other Devices | 0/3 | vsock, RNG, pmem | |
| API | 0/3 | **All - Critical** | No programmatic control |
| Snapshots | 0/2 | All | |
| Security | 0/2 | Jailer | Different model on macOS |
| Observability | 0/2 | Logging, metrics | |

### Roadmap to Feature Parity

#### Phase 1: Critical (Required for basic workloads)
- [ ] **VirtIO Block** - Persistent storage for root filesystem
- [ ] **VirtIO Net** - Network connectivity via TAP/vmnet
- [ ] **Multiple vCPUs** - Parallel workload execution
- [ ] **API Server** - Programmatic VM control

#### Phase 2: Important (Required for production)
- [ ] **Vsock** - Efficient host-guest communication
- [ ] **Logging API** - Structured logging to files
- [ ] **Metrics** - Performance monitoring
- [ ] **Jailer equivalent** - App Sandbox on macOS?

#### Phase 3: Nice to Have
- [ ] **Snapshots** - Fast VM cloning/restore (if HVF supports)
- [ ] **MMDS** - Cloud-style metadata service
- [ ] **Rate Limiting** - I/O throttling
- [ ] **Balloon** - Dynamic memory management

### Why Features Are Missing

The macOS port uses different architecture:

| Linux Firecracker | macOS Port |
|-------------------|------------|
| KVM (kernel module) | HVF (userspace framework) |
| irqfd for async interrupts | Polling-based injection |
| ioeventfd for async I/O | Synchronous MMIO |
| eventfd signaling | No direct equivalent |

**Key technical blockers:**
- **No irqfd/ioeventfd**: VirtIO performance depends on these
- **Different interrupt model**: HVF requires explicit injection
- **No KSM**: Can't deduplicate memory across VMs

---

## Running Tests

### Unit Tests

```bash
# Build tests (from repo root)
cargo test --package firecracker-macos --no-run

# Sign test binary
codesign --sign - --force --entitlements=entitlements.plist \
    build/cargo_target/debug/deps/firecracker_macos-*

# Run tests
cargo test --package firecracker-macos -- --test-threads=1
```

### End-to-End Test

```bash
# From repo root - requires kernel and initramfs already set up
./src/firecracker-macos/tests/test_interactive_shell.sh
```

---

## Troubleshooting

### "hv_vm_create failed"

The binary needs to be signed with hypervisor entitlement:

```bash
codesign --sign - --force --entitlements=entitlements.plist \
    build/cargo_target/debug/firecracker-macos
```

### No output

- Ensure kernel is uncompressed ARM64 Image format
- Check that `earlycon=pl011,mmio,0x09000000` is in cmdline
- Try with `earlyprintk` added to cmdline

### Kernel panic before init

- Verify initramfs has executable `/init`
- Check cmdline has `rdinit=/init`

### Debugging

**Verbose mode** - shows GIC interrupt handling and system register traps:

```bash
./build/cargo_target/debug/firecracker-macos --verbose \
    --kernel /tmp/vmlinux.extracted ...
```

**Serial I/O debugging** - shows all characters transmitted/received:

```bash
FC_SERIAL_DEBUG=1 ./build/cargo_target/debug/firecracker-macos \
    --kernel /tmp/vmlinux.extracted ...
```

---

## References

- [Apple Hypervisor.framework Documentation](https://developer.apple.com/documentation/hypervisor)
- [Firecracker Design](../../docs/design.md)
- [Development History](../../HISTORY.md)
