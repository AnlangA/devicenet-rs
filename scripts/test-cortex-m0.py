"""Run the freestanding C validation ELFs on Unicorn's Cortex-M0 CPU model.

Optional test dependency: unicorn. Build the ELFs with test-ffi.ps1 -CortexM0.
The ELF entry point is main; this harness provides zeroed BSS and an 8 KiB stack.
Pass --budget scripts/resource-budget.json to check the current build manifest.
"""
import argparse
import json
from pathlib import Path
from struct import unpack_from

from unicorn import Uc, UC_ARCH_ARM, UC_HOOK_MEM_WRITE, UC_MODE_MCLASS, UC_MODE_THUMB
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
    stack_top = ram + 8192
    cpu.mem_map(ram, stack_top - ram)
    # Count actual writes, including stores of zero. Untouched stack frame
    # space and interrupts outside these fixtures are not included.
    lowest = stack_top

    def record_write(_cpu, _access, address, _size, _value, _context):
        nonlocal lowest
        lowest = min(lowest, address)

    cpu.hook_add(UC_HOOK_MEM_WRITE, record_write, begin=ram, end=stack_top - 1)
    cpu.reg_write(UC_ARM_REG_XPSR, 1 << 24)
    cpu.reg_write(UC_ARM_REG_SP, stack_top)
    cpu.reg_write(UC_ARM_REG_LR, stop | 1)
    # The multi-node recovery fixture drives several thousand virtual bus ticks.
    cpu.emu_start(entry, stop, count=300_000_000)
    pc, result = cpu.reg_read(UC_ARM_REG_PC), cpu.reg_read(UC_ARM_REG_R0)
    if pc != stop or result:
        raise RuntimeError(f"{image.name}: PC={pc:#x}, main result={result}")
    touched = stack_top - lowest
    print(f"{image.name}: main returned 0, stack touched {touched} B")
    return touched


def verify(directory, manifest, budget):
    """Enforce per-target Flash, per-profile RAM and per-image stack limits."""
    sizes, stacks, failures = {}, {}, []

    def check(name, measured, limit):
        if measured > limit:
            failures.append(f"{name}: {measured} B exceeds {limit} B")

    expected = {f"{target}/{profile}" for target, profiles in budget["flash"].items()
                for profile in profiles}
    for row in manifest["sizes"]:
        target, profile = row["Target"], row["Profile"]
        key = f"{target}/{profile}"
        if key in sizes or key not in expected:
            raise ValueError(f"Unexpected or duplicate build: {key}")
        flash = row["Text"] + row["Data"]
        ram = row["Data"] + row["Bss"]
        sizes[key] = {"flash": flash, "static_ram": ram}
        check(f"{key} Flash", flash, budget["flash"][target][profile])
        check(f"{key} static RAM", ram, budget["static_ram"][profile])
    if not expected or expected != sizes.keys():
        raise ValueError(f"Incomplete build matrix: {sorted(expected - sizes.keys())}")

    for name in manifest["images"]:
        if Path(name).name != name or not name.endswith(".elf") or name in stacks:
            raise ValueError(f"Invalid or duplicate fixture: {name}")
        stacks[name] = run(directory / name)
        check(f"{name} stack", stacks[name], budget["m0_stack"])
    if not stacks:
        raise ValueError("No Cortex-M0 tests in the current build")
    report = directory / "resource-usage.json"
    result = {"sizes": sizes, "m0_stack_touched": stacks, "failures": failures}
    report.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"{len(sizes)} builds, {len(stacks)} M0 fixtures, peak {max(stacks.values())} B")
    print(f"Resource report: {report}")
    if failures:
        raise SystemExit("\n".join(failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--budget", type=Path, help="Enforce resource thresholds in this JSON file")
    args = parser.parse_args()
    directory = Path(__file__).resolve().parents[1] / "target/ffi-check"
    manifest_path = directory / "artifacts.json"
    if args.budget or manifest_path.exists():
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        if args.budget:
            verify(directory, manifest, json.loads(args.budget.read_text(encoding="utf-8")))
            return
        images = [directory / name for name in manifest["images"]]
    else:
        images = sorted(directory.glob("*.elf"))
    if not images:
        raise SystemExit("Build the Cortex-M0 test ELFs first")
    for image in images:
        run(image)


if __name__ == "__main__":
    main()
