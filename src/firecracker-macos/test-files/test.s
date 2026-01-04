// Minimal ARM64 test program that writes to serial and halts
// Assemble with: clang -target aarch64-none-elf -c test.s -o test.o
//                ld.lld -Ttext=0x80200000 --oformat binary test.o -o test.bin

.global _start
.text

_start:
    // Write 'H' to serial at 0x09000000
    mov x1, #0x09000000
    mov w0, #'H'
    str w0, [x1]

    // Write 'i' to serial
    mov w0, #'i'
    str w0, [x1]

    // Write newline
    mov w0, #'\n'
    str w0, [x1]

    // Halt (WFI instruction)
1:  wfi
    b 1b
