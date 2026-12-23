#!/usr/bin/env bash
# Regenera los ELF de prueba (necesita clang y lld con soporte RISC-V).
# Los binarios están versionados: solo hace falta si cambian los .c.
set -euo pipefail
cd "$(dirname "$0")/../crates/rv32-core/tests/fixtures"
for src in *.c; do
    clang --target=riscv32-unknown-elf -march=rv32im -mabi=ilp32 -O1 -ffreestanding \
        -nostdlib -static -fuse-ld=lld -Wl,--build-id=none -mno-relax \
        -o "${src%.c}.elf" "$src"
    echo "generado ${src%.c}.elf"
done
