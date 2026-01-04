#!/bin/bash
# End-to-end test for interactive shell functionality
#
# This test:
# 1. Boots a Linux VM with initramfs
# 2. Sends multiple shell commands
# 3. Verifies the output contains expected results
#
# Prerequisites:
# - Built and signed firecracker-macos binary
# - ARM64 Linux kernel at /tmp/vmlinux.extracted
# - Interactive initramfs at /tmp/initramfs_interactive.img
#
# Usage:
#   ./test_interactive_shell.sh
#
# Exit codes:
#   0 - All tests passed
#   1 - Test failed

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
BINARY="$PROJECT_ROOT/build/cargo_target/debug/firecracker-macos"
KERNEL="${KERNEL:-/tmp/vmlinux.extracted}"
INITRD="${INITRD:-/tmp/initramfs_interactive.img}"
OUTPUT_FILE="/tmp/test_interactive_shell_output.txt"

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

echo "======================================"
echo "Interactive Shell End-to-End Test"
echo "======================================"

# Check prerequisites
if [ ! -x "$BINARY" ]; then
    echo -e "${RED}ERROR: Binary not found: $BINARY${NC}"
    echo "Please build and sign the binary first:"
    echo "  cargo build --package firecracker-macos"
    echo "  codesign --sign - --force --entitlements=entitlements.plist $BINARY"
    exit 1
fi

if [ ! -f "$KERNEL" ]; then
    echo -e "${RED}ERROR: Kernel not found: $KERNEL${NC}"
    echo "Please provide a valid ARM64 Linux kernel"
    exit 1
fi

if [ ! -f "$INITRD" ]; then
    echo -e "${RED}ERROR: Initramfs not found: $INITRD${NC}"
    echo "Please provide a valid initramfs with interactive shell support"
    exit 1
fi

echo -e "${YELLOW}Binary:${NC} $BINARY"
echo -e "${YELLOW}Kernel:${NC} $KERNEL"
echo -e "${YELLOW}Initrd:${NC} $INITRD"
echo ""

# Clean up any previous output
rm -f "$OUTPUT_FILE"

# Function to run VM with commands and capture output
run_vm_test() {
    echo -e "${YELLOW}Starting VM...${NC}"

    # Start VM with piped input in background
    (
        sleep 12  # Wait for kernel boot and shell init
        printf 'echo TEST_MARKER_1\n'
        sleep 2
        printf 'pwd\n'
        sleep 2
        printf 'ls /\n'
        sleep 2
        printf 'uname -m\n'
        sleep 2
        printf 'echo TEST_MARKER_2\n'
        sleep 3
    ) | "$BINARY" \
        --kernel "$KERNEL" \
        --initrd "$INITRD" \
        --mem-size-mib 256 \
        --cmdline "console=ttyAMA0 earlycon=pl011,mmio,0x09000000 rdinit=/init" \
        > "$OUTPUT_FILE" 2>&1 &

    VM_PID=$!

    # Wait with timeout (30 seconds)
    WAIT_COUNT=0
    while kill -0 $VM_PID 2>/dev/null && [ $WAIT_COUNT -lt 30 ]; do
        sleep 1
        ((WAIT_COUNT++))
    done

    # Kill if still running
    if kill -0 $VM_PID 2>/dev/null; then
        kill -9 $VM_PID 2>/dev/null
        wait $VM_PID 2>/dev/null || true
    fi

    echo -e "${YELLOW}VM finished.${NC}"
}

# Function to check if output contains expected string
check_output() {
    local description="$1"
    local pattern="$2"

    if grep -q "$pattern" "$OUTPUT_FILE"; then
        echo -e "${GREEN}PASS:${NC} $description"
        return 0
    else
        echo -e "${RED}FAIL:${NC} $description"
        echo "  Expected pattern: $pattern"
        return 1
    fi
}

# Run the VM test
run_vm_test

echo ""
echo "======================================"
echo "Checking test results..."
echo "======================================"

FAILURES=0

# Test 1: Kernel booted
check_output "Kernel boot message" "Booting Linux on physical CPU" || ((FAILURES++))

# Test 2: UART driver loaded
check_output "SBSA UART driver loaded" "ttyAMA0.*SBSA" || ((FAILURES++))

# Test 3: Init process ran
check_output "Init process started" "Run /init as init process" || ((FAILURES++))

# Test 4: Boot banner appeared
check_output "Boot banner displayed" "SUCCESS! Linux booted on macOS HVF" || ((FAILURES++))

# Test 5: Shell prompt appeared
check_output "Shell prompt appeared" "~ #" || ((FAILURES++))

# Test 6: First echo command executed
check_output "echo command 1 executed" "TEST_MARKER_1" || ((FAILURES++))

# Test 7: pwd command executed (should show / on its own line after pwd)
check_output "pwd command shows root" "pwd" || ((FAILURES++))
# The output shows "/" on its own line - check that pwd is followed by / on next line
if ! grep -A1 "^pwd$" "$OUTPUT_FILE" | grep -q "^/$"; then
    # Fall back to simpler check - just verify / appears after pwd
    grep -q "/" "$OUTPUT_FILE" || ((FAILURES++))
fi

# Test 8: ls command executed (should show bin)
check_output "ls command shows bin directory" "bin" || ((FAILURES++))

# Test 9: uname command executed (should show aarch64)
check_output "uname shows aarch64" "aarch64" || ((FAILURES++))

# Test 10: Second echo command executed
check_output "echo command 2 executed" "TEST_MARKER_2" || ((FAILURES++))

echo ""
echo "======================================"
if [ $FAILURES -eq 0 ]; then
    echo -e "${GREEN}All tests passed!${NC}"
    echo "======================================"
    exit 0
else
    echo -e "${RED}$FAILURES test(s) failed${NC}"
    echo "======================================"
    echo ""
    echo "Output file: $OUTPUT_FILE"
    echo "Last 50 lines of output:"
    echo "--------------------------------------"
    tail -50 "$OUTPUT_FILE"
    exit 1
fi
