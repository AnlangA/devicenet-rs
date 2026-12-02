"""Run the freestanding C validation ELFs on Unicorn's Cortex-M0 CPU model.

Optional test dependency: unicorn. Build the ELFs with test-ffi.ps1 -CortexM0.
The ELF entry point is main; this harness provides zeroed BSS and an 8 KiB stack.
"""
from pathlib import Path
from struct import unpack_from

from unicorn import Uc, UC_ARCH_ARM, UC_MODE_MCLASS, UC_MODE_THUMB
from unicorn.arm_const import (
    UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0, UC_ARM_REG_SP, UC_ARM_REG_XPSR,
    UC_CPU_ARM_CORTEX_M0,
)


def run(image):
    data = image.read_bytes()
    if data[:6] != b"\x7fELF\x01\x01" or unpack_from("<H", data, 18)[0] != 40:
        raise ValueError(f"Expected a little-endian ARM ELF32: {image}")
    entry, phoff = unpack_from("<II", data, 24)
    size, count = unpack_from("<HH", data, 42)
    cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M0)
    mapped = set()
    for i in range(count):
        kind, offset, addr, _, filesz, memsz, _, _ = unpack_from("<8I", data, phoff + i * size)
        if kind != 1 or not memsz:
            continue
        for page in range(addr & ~4095, (addr + memsz + 4095) & ~4095, 4096):
            if page not in mapped:
                mapped.add(page)
                cpu.mem_map(page, 4096)
        if filesz:
            cpu.mem_write(addr, data[offset:offset + filesz])
    stop, ram = 0x8000, 0x20000000
    cpu.mem_map(stop, 4096)
    cpu.mem_map(ram, 8192)
    cpu.reg_write(UC_ARM_REG_XPSR, 1 << 24)
    cpu.reg_write(UC_ARM_REG_SP, ram + 8192)
    cpu.reg_write(UC_ARM_REG_LR, stop | 1)
    # The multi-node recovery fixture drives several thousand virtual bus ticks.
    cpu.emu_start(entry, stop, count=300_000_000)
    pc, result = cpu.reg_read(UC_ARM_REG_PC), cpu.reg_read(UC_ARM_REG_R0)
    if pc != stop or result:
        raise RuntimeError(f"{image.name}: PC={pc:#x}, main result={result}")
    print(f"{image.name}: main returned 0")


if __name__ == "__main__":
    directory = Path(__file__).resolve().parents[1] / "target/ffi-check"
    images = sorted(directory.glob("*.elf"))
    if not images:
        raise SystemExit("Build the Cortex-M0 test ELFs first")
    for image in images:
        run(image)
