#!/bin/bash
# Download ARM64 Linux kernel and create minimal initrd for testing
# Usage: ./get-test-kernel.sh

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
DEST_DIR="${SCRIPT_DIR}/test-files"

mkdir -p "${DEST_DIR}"
cd "${DEST_DIR}"

echo "=== Downloading ARM64 Linux kernel ==="
# Download kernel from Firecracker's CI artifacts
KERNEL_URL="https://s3.amazonaws.com/spec.ccfc.min/firecracker-ci/v1.11/aarch64/vmlinux-6.1.102"
if [ ! -f "vmlinux" ]; then
    echo "Downloading kernel from ${KERNEL_URL}..."
    curl -L -o vmlinux "${KERNEL_URL}"
    echo "Kernel downloaded: $(ls -lh vmlinux | awk '{print $5}')"
else
    echo "Kernel already exists, skipping download"
fi

echo ""
echo "=== Creating minimal initrd with busybox ==="

# Check if we have Docker for cross-compilation
if command -v docker &> /dev/null; then
    echo "Using Docker to create ARM64 initrd..."

    # Create initrd using Docker with ARM64 Alpine
    docker run --rm --platform linux/arm64 -v "${DEST_DIR}:/output" alpine:latest sh -c '
        apk add --no-cache busybox-static cpio

        # Create initramfs structure
        mkdir -p /initramfs/{bin,sbin,etc,proc,sys,dev,tmp,root}

        # Copy busybox
        cp /bin/busybox /initramfs/bin/

        # Create symlinks for common commands
        cd /initramfs/bin
        for cmd in sh ash ls cat echo pwd mkdir rm cp mv mount umount ps kill sleep date \
                   grep sed awk head tail wc sort uniq cut tr test [ \
                   df du free top clear env export set unset id whoami; do
            ln -sf busybox "$cmd"
        done
        cd /initramfs/sbin
        ln -sf ../bin/busybox init
        ln -sf ../bin/busybox poweroff
        ln -sf ../bin/busybox reboot
        ln -sf ../bin/busybox halt

        # Create init script
        cat > /initramfs/init << "INIT_EOF"
#!/bin/sh
# Mount essential filesystems
mount -t proc none /proc
mount -t sysfs none /sys
mount -t devtmpfs none /dev 2>/dev/null || mknod -m 666 /dev/null c 1 3

# Clear screen and show welcome
clear 2>/dev/null || true
echo ""
echo "=========================================="
echo "  Firecracker macOS - Linux microVM"
echo "=========================================="
echo ""
echo "Welcome to the minimal busybox shell!"
echo "Type 'help' for available commands."
echo "Type 'poweroff' to shutdown."
echo ""

# Start shell
exec /bin/sh
INIT_EOF
        chmod +x /initramfs/init

        # Create /etc files
        echo "root:x:0:0:root:/root:/bin/sh" > /initramfs/etc/passwd
        echo "root:x:0:" > /initramfs/etc/group
        echo "firecracker-macos" > /initramfs/etc/hostname

        # Create initramfs
        cd /initramfs
        find . | cpio -o -H newc 2>/dev/null | gzip > /output/initrd.img

        echo "initrd created: $(ls -lh /output/initrd.img | awk \"{print \$5}\")"
    '
else
    echo "Docker not found. Downloading pre-built initrd..."
    # Alternative: download a minimal initrd
    INITRD_URL="https://s3.amazonaws.com/spec.ccfc.min/firecracker-ci/v1.11/aarch64/ubuntu-22.04.initrd"
    if [ ! -f "initrd.img" ]; then
        curl -L -o initrd.img "${INITRD_URL}"
        echo "initrd downloaded: $(ls -lh initrd.img | awk '{print $5}')"
    fi
fi

echo ""
echo "=== Test files ready ==="
echo ""
echo "Files in ${DEST_DIR}:"
ls -lh "${DEST_DIR}"
echo ""
echo "To run the VM:"
echo ""
echo "  cd ${SCRIPT_DIR}/../.."
echo "  ./build/cargo_target/debug/firecracker-macos \\"
echo "      --kernel ${DEST_DIR}/vmlinux \\"
echo "      --initrd ${DEST_DIR}/initrd.img \\"
echo "      --mem-size 256"
echo ""
