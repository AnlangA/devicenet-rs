#!/usr/bin/env python3
"""Reproducible verifier for CT31.4-DN EMFC catalog (.json & .md).

Validates:
1. DNetCT.exe SHA-256, ImageBase (0x400000), and PE sections.
2. Catalog JSON schema completeness across all 18 required classes.
3. Every vtable RVA/VA, slot pointer, disassembled instruction mnemonic, and .rdata string
   cited in ct31_4_emfc_catalog.json directly against DNetCT.exe via pefile + capstone.
4. dpo.dat Profile 039 rule and CLI .cfg keys.
5. Cross-file consistency between ct31_4_emfc_catalog.json and ct31_4_emfc_catalog.md.
6. Every file:line citation in the Gap Matrix exists and line numbers are within bounds.
"""

from __future__ import annotations

import hashlib
import json
import re
import struct
import sys
from pathlib import Path

import pefile
from capstone import CS_ARCH_X86, CS_MODE_32, Cs

SCRIPT_DIR = Path(__file__).resolve().parent
DEVICENET_RS_ROOT = SCRIPT_DIR.parent
BD_H06_ROOT = Path(r"e:\workspace\bd_h06_firmware")
DNETCT_EXE = Path(r"C:\ODVA\CT31.4_DeviceNetConform\DNetCT.exe")
DPO_DAT = Path(r"C:\ODVA\CT31.4_DeviceNetConform\dpo.dat")
CATALOG_JSON = DEVICENET_RS_ROOT / "docs" / "ct31_4_emfc_catalog.json"
CATALOG_MD = DEVICENET_RS_ROOT / "docs" / "ct31_4_emfc_catalog.md"

REQUIRED_CLASSES = {
    "CDupMacTest",
    "CXprtLyrTest",
    "CG2SrvrTest",
    "CUCMMTest",
    "CProfileTest",
    "CIdObjTest",
    "CMRObjTest",
    "CDNObjTest",
    "CAsmObjTest",
    "CCxnObjTest",
    "CAckObjTest",
    "CSDSObjTest",
    "CSASObjTest",
    "CSAAObjTest",
    "CSSCObjTest",
    "CSGCObjTest",
    "CStcData",
    "CRunTestsCfg",
}


def parse_hex(val: str) -> int:
    return int(val, 16)


def read_cstr(pe: pefile.PE, data: bytes, rva: int, maxlen: int = 256) -> str:
    off = pe.get_offset_from_rva(rva)
    end = data.find(b"\x00", off, off + maxlen)
    if end == -1:
        end = off + maxlen
    return data[off:end].decode("latin-1", errors="replace")


def check_file_line(root: Path, spec: str) -> tuple[bool, str]:
    m = re.match(r"^(.+?):(\d+)(?:-(\d+))?$", spec)
    if not m:
        return False, f"Unparseable file:line spec {spec!r}"
    rel, start_s, end_s = m.group(1), m.group(2), m.group(3)
    path = root / rel
    if not path.is_file():
        return False, f"Missing file {path}"
    total_lines = len(path.read_text(encoding="utf-8", errors="replace").splitlines())
    start = int(start_s)
    end = int(end_s) if end_s else start
    if start < 1 or end < start or end > total_lines:
        return False, f"Line range {start}-{end} out of bounds (1..{total_lines}) in {path}"
    return True, f"ok ({total_lines} lines)"


def find_enclosing_func_start(
    pe: pefile.PE,
    exe_bytes: bytes,
    ib: int,
    md_cs: Cs,
    text_start: int,
    rva: int,
) -> int | None:
    off = pe.get_offset_from_rva(rva)
    text_off_min = pe.get_offset_from_rva(text_start)
    if off > text_off_min and exe_bytes[off - 1] == 0xCC:
        return rva
    limit = max(text_off_min, off - 0x4000)
    # Prefer 2+ byte 0xCC MSVC function padding boundaries, then 1-byte 0xCC
    for min_cc in (2, 1):
        for p in range(off - 1, limit + min_cc - 1, -1):
            if exe_bytes[p] != 0xCC and all(exe_bytes[p - k] == 0xCC for k in range(1, min_cc + 1)):
                cand_rva = rva - (off - p)
                insns = list(md_cs.disasm(exe_bytes[p : off + 16], ib + cand_rva))
                addrs = {i.address - ib: i for i in insns}
                if rva in addrs and addrs[rva].mnemonic != "int3":
                    return cand_rva
    return None


def main() -> int:
    failures: list[str] = []

    if not CATALOG_JSON.is_file():
        print(f"FAIL: Missing {CATALOG_JSON}")
        return 1
    if not CATALOG_MD.is_file():
        print(f"FAIL: Missing {CATALOG_MD}")
        return 1
    if not DNETCT_EXE.is_file():
        print(f"FAIL: Missing {DNETCT_EXE}")
        return 1

    json_text = CATALOG_JSON.read_text(encoding="utf-8")
    catalog = json.loads(json_text)
    md_text = CATALOG_MD.read_text(encoding="utf-8")
    md_text_lower = md_text.lower()

    # 1. Verify DNetCT.exe SHA-256 and PE metadata
    exe_bytes = DNETCT_EXE.read_bytes()
    actual_sha = hashlib.sha256(exe_bytes).hexdigest().upper()
    expected_sha = catalog["binary"]["sha256"].upper()
    if actual_sha != expected_sha:
        failures.append(f"SHA-256 mismatch: expected {expected_sha}, got {actual_sha}")
    else:
        print(f"[PASS] DNetCT.exe SHA-256 verified: {actual_sha}")

    pe = pefile.PE(data=exe_bytes, fast_load=True)
    ib = pe.OPTIONAL_HEADER.ImageBase
    expected_ib = parse_hex(catalog["binary"]["image_base"])
    if ib != expected_ib:
        failures.append(f"ImageBase mismatch: expected 0x{expected_ib:08x}, got 0x{ib:08x}")
    else:
        print(f"[PASS] ImageBase verified: 0x{ib:08x}")

    sec_map = {s.Name.rstrip(b"\x00").decode("ascii", "replace"): s for s in pe.sections}
    sec_ok = True
    for sec_name, sec_info in catalog["binary"]["sections"].items():
        if sec_name not in sec_map:
            failures.append(f"Missing PE section {sec_name}")
            sec_ok = False
            continue
        sec = sec_map[sec_name]
        if sec.VirtualAddress != parse_hex(sec_info["rva"]) or (ib + sec.VirtualAddress) != parse_hex(sec_info["va"]):
            failures.append(f"Section {sec_name} RVA/VA mismatch")
            sec_ok = False
        elif sec.Misc_VirtualSize != parse_hex(sec_info["virtual_size"]):
            failures.append(f"Section {sec_name} VirtualSize mismatch")
            sec_ok = False
    if sec_ok:
        print(f"[PASS] PE sections verified: {', '.join(catalog['binary']['sections'])}")

    text_sec = sec_map.get(".text")
    rdata_sec = sec_map.get(".rdata")
    if text_sec is None or rdata_sec is None:
        failures.append("Required .text or .rdata PE section missing")
    text_start = text_sec.VirtualAddress if text_sec else 0
    text_end = (text_sec.VirtualAddress + text_sec.Misc_VirtualSize) if text_sec else 0

    # 2. Verify all 18 classes, vtables, slots, and instruction/string landmarks
    md_cs = Cs(CS_ARCH_X86, CS_MODE_32)
    classes = catalog.get("classes", [])
    seen_classes = {c["name"] for c in classes}
    missing_classes = REQUIRED_CLASSES - seen_classes
    if missing_classes:
        failures.append(f"Missing required classes: {sorted(missing_classes)}")
    else:
        print(f"[PASS] All {len(REQUIRED_CLASSES)} required classes present in JSON")

    landmark_count = 0
    slot_count = 0
    landmark_ok = True
    known_mnemonics: dict[int, str] = {}
    seen_landmark_rvas: set[int] = set()
    for cls in classes:
        cname = cls["name"]
        vt_rva = parse_hex(cls["vtable_rva"])
        vt_va = parse_hex(cls["vtable_va"])
        if vt_va != ib + vt_rva:
            failures.append(f"{cname}: vtable_va 0x{vt_va:08x} != ImageBase + 0x{vt_rva:06x}")
            landmark_ok = False
        for slot_idx_s, slot_rva_s in cls.get("slots", {}).items():
            slot_idx = int(slot_idx_s)
            expected_slot_rva = parse_hex(slot_rva_s)
            off = pe.get_offset_from_rva(vt_rva + slot_idx * 4)
            actual_va = struct.unpack_from("<I", exe_bytes, off)[0]
            actual_rva = actual_va - ib
            if actual_rva != expected_slot_rva:
                failures.append(
                    f"{cname} vtable[{slot_idx}]: expected RVA 0x{expected_slot_rva:06x}, got 0x{actual_rva:06x}"
                )
                landmark_ok = False
            slot_count += 1
        for lm in cls.get("landmarks", []):
            rva = parse_hex(lm["rva"])
            seen_landmark_rvas.add(rva)
            known_mnemonics[rva] = lm["mnemonic"]
            off = pe.get_offset_from_rva(rva)
            insns = list(md_cs.disasm(exe_bytes[off : off + 16], ib + rva))
            if not insns:
                failures.append(f"{cname} landmark 0x{rva:06x}: failed to disassemble")
                landmark_ok = False
                continue
            if insns[0].mnemonic != lm["mnemonic"]:
                failures.append(
                    f"{cname} landmark 0x{rva:06x}: expected mnemonic {lm['mnemonic']!r}, got {insns[0].mnemonic!r}"
                )
                landmark_ok = False
            if "string_rva" in lm:
                str_rva = parse_hex(lm["string_rva"])
                actual_str = read_cstr(pe, exe_bytes, str_rva)
                if not actual_str.startswith(lm["string_prefix"]):
                    failures.append(
                        f"{cname} string 0x{str_rva:06x}: expected prefix {lm['string_prefix']!r}, got {actual_str[:60]!r}"
                    )
                    landmark_ok = False
                expected_va_hex = hex(ib + str_rva)
                if expected_va_hex not in insns[0].op_str:
                    failures.append(
                        f"{cname} landmark 0x{rva:06x}: op_str {insns[0].op_str!r} does not reference {expected_va_hex}"
                    )
                    landmark_ok = False
            landmark_count += 1
        if cname not in md_text:
            failures.append(f"Markdown missing class name {cname}")
            landmark_ok = False

    required_remediated_landmarks = {
        0x01bdaf,
        0x01be41,
        0x01dfc2,
        0x01f033,
        0x01f065,
        0x01f146,
        0x0e43e0,
        0x0e4453,
        0x0e715d,
        0x0e7192,
        0x0c3c50,
    }
    missing_remediated = required_remediated_landmarks - seen_landmark_rvas
    if missing_remediated:
        failures.append(
            "Missing required remediated landmark RVAs: "
            + ", ".join(f"0x{x:06x}" for x in sorted(missing_remediated))
        )
        landmark_ok = False

    if landmark_ok:
        print(f"[PASS] Verified {slot_count} vtable slots and {landmark_count} binary instruction/string landmarks")

    # 3. Verify test_cases schema, VA=ImageBase+RVA, .text instruction boundary, and Markdown presence
    test_cases = catalog.get("test_cases", [])
    tc_ok = True
    if len(test_cases) < 20:
        failures.append(f"Expected >= 20 catalog test cases, found {len(test_cases)}")
        tc_ok = False
    required_tc_fields = {
        "id",
        "name",
        "class",
        "rva",
        "va",
        "trigger_condition",
        "stc_prerequisites",
        "can_frames",
        "expected_status",
        "spec_clauses",
        "observation_type",
        "gap_ids",
    }
    for tc in test_cases:
        missing_fields = required_tc_fields - set(tc.keys())
        if missing_fields:
            failures.append(f"Test {tc.get('id', '?')} missing fields: {sorted(missing_fields)}")
            tc_ok = False
            continue
        rva = parse_hex(tc["rva"])
        va = parse_hex(tc["va"])
        if va != ib + rva:
            failures.append(f"Test {tc['id']}: VA 0x{va:08x} != ImageBase + 0x{rva:06x}")
            tc_ok = False
        if not (text_start <= rva < text_end):
            failures.append(f"Test {tc['id']}: RVA 0x{rva:06x} outside .text (0x{text_start:06x}..0x{text_end:06x})")
            tc_ok = False
        else:
            off = pe.get_offset_from_rva(rva)
            insns = list(md_cs.disasm(exe_bytes[off : off + 16], ib + rva))
            if not insns or insns[0].mnemonic == "int3":
                failures.append(f"Test {tc['id']}: RVA 0x{rva:06x} failed valid instruction decode")
                tc_ok = False
            elif rva in known_mnemonics and insns[0].mnemonic != known_mnemonics[rva]:
                failures.append(
                    f"Test {tc['id']}: RVA 0x{rva:06x} decoded {insns[0].mnemonic!r} != landmark {known_mnemonics[rva]!r}"
                )
                tc_ok = False
        if not tc["spec_clauses"] or not tc["can_frames"].get("request") or not tc["can_frames"].get("response"):
            failures.append(f"Test {tc['id']}: empty spec_clauses or can_frames")
            tc_ok = False
        if tc["class"] not in REQUIRED_CLASSES:
            failures.append(f"Test {tc['id']}: unknown class {tc['class']}")
            tc_ok = False
        if tc["id"] not in md_text:
            failures.append(f"Markdown missing test ID {tc['id']}")
            tc_ok = False
        if tc["rva"].lower() not in md_text_lower:
            failures.append(f"Markdown missing test {tc['id']} RVA {tc['rva']}")
            tc_ok = False
        if tc["va"].lower() not in md_text_lower:
            failures.append(f"Markdown missing test {tc['id']} VA {tc['va']}")
            tc_ok = False
    if tc_ok:
        print(f"[PASS] Verified {len(test_cases)} structured test cases (.text decode + Markdown parity)")

    # 4. Verify dpo.dat Profile 039 and all 16 CLI .cfg keys in .rdata
    if not DPO_DAT.is_file():
        failures.append(f"Missing {DPO_DAT}")
    else:
        dpo_lines = DPO_DAT.read_text(encoding="latin-1").splitlines()
        expected_dpo = catalog["stc_eds_cfg_rules"]["dpo_profile_039"]
        if expected_dpo not in dpo_lines:
            failures.append("dpo.dat missing expected Profile 039 EMFC line")
        else:
            print("[PASS] dpo.dat Profile 039 line verified")

    cli_keys = catalog.get("stc_eds_cfg_rules", {}).get("cli_cfg_keys", [])
    cli_ok = True
    if len(cli_keys) != 16:
        failures.append(f"Expected 16 cli_cfg_keys, found {len(cli_keys)}")
        cli_ok = False
    if rdata_sec is not None:
        rdata_bytes = exe_bytes[
            rdata_sec.PointerToRawData : rdata_sec.PointerToRawData + rdata_sec.Misc_VirtualSize
        ]
        for key in cli_keys:
            needle = key.encode("ascii") + b"\x00"
            if needle not in rdata_bytes:
                failures.append(f"CLI .cfg key {key!r} not found in DNetCT.exe .rdata")
                cli_ok = False
    else:
        cli_ok = False
    if cli_ok:
        print(f"[PASS] Verified {len(cli_keys)} CLI .cfg keys in DNetCT.exe .rdata")

    # 5. Verify Gap Matrix completeness and every file:line citation
    gaps = catalog.get("gap_matrix", [])
    gap_ids = {g["id"] for g in gaps}
    gap_ok = True
    for tc in test_cases:
        for gid in tc["gap_ids"]:
            if gid not in gap_ids:
                failures.append(f"Test {tc['id']} references unknown gap_id {gid}")
                gap_ok = False
    file_line_checks = 0
    for g in gaps:
        if g["id"] not in md_text:
            failures.append(f"Markdown missing Gap ID {g['id']}")
            gap_ok = False
        if g["severity"] not in {"P0", "P1", "P2"}:
            failures.append(f"Gap {g['id']} invalid severity {g['severity']}")
            gap_ok = False
        for loc in g["devicenet_rs_locations"]:
            ok, msg = check_file_line(DEVICENET_RS_ROOT, loc)
            file_line_checks += 1
            if not ok:
                failures.append(f"Gap {g['id']} devicenet-rs: {msg}")
                gap_ok = False
        for loc in g["firmware_locations"]:
            if ":" in loc:
                ok, msg = check_file_line(BD_H06_ROOT, loc)
                file_line_checks += 1
                if not ok:
                    failures.append(f"Gap {g['id']} firmware: {msg}")
                    gap_ok = False
            else:
                path = BD_H06_ROOT / loc
                file_line_checks += 1
                if not path.is_file():
                    failures.append(f"Gap {g['id']} firmware missing file: {path}")
                    gap_ok = False
    if gap_ok:
        print(f"[PASS] Verified {len(gaps)} Gap Matrix entries and {file_line_checks} file:line references")

    # 6. Verify all .text 0xA..0xB RVA ranges in MD & JSON decode cleanly at start & end boundaries
    range_pat = re.compile(r"0x([0-9a-fA-F]+)\.\.0x([0-9a-fA-F]+)")
    text_ranges: set[tuple[int, int]] = set()
    for src_text in (md_text, json_text):
        for m in range_pat.finditer(src_text):
            a_s, b_s = m.group(1), m.group(2)
            # Skip <=4-hex-digit non-RVA CIP constants/unit codes (e.g., 0x80..0xFF, 0x1200..0x1207, 0x1020..0xFE20)
            if len(a_s) <= 4 and len(b_s) <= 4:
                continue
            a, b = int(a_s, 16), int(b_s, 16)
            # Skip .data/.rdata VA ranges (e.g., 0x86db20..0x86dd40) and out-of-.text ranges
            if a >= ib or b >= ib:
                continue
            if text_start <= a < text_end or text_start <= b < text_end:
                text_ranges.add((a, b))

    range_ok = True
    for start_rva, end_rva in sorted(text_ranges):
        if not (text_start <= start_rva < end_rva < text_end):
            failures.append(f"RVA range 0x{start_rva:06x}..0x{end_rva:06x} invalid or outside .text")
            range_ok = False
            continue
        func_start = find_enclosing_func_start(pe, exe_bytes, ib, md_cs, text_start, start_rva)
        if func_start is None:
            failures.append(f"RVA range start 0x{start_rva:06x} (in 0x{start_rva:06x}..0x{end_rva:06x}) is mid-instruction or unaligned")
            range_ok = False
            continue
        off_s = pe.get_offset_from_rva(start_rva)
        insns = list(md_cs.disasm(exe_bytes[off_s : off_s + (end_rva - start_rva) + 32], ib + start_rva))
        insn_addrs = {i.address - ib: i for i in insns}
        if start_rva not in insn_addrs or insn_addrs[start_rva].mnemonic == "int3":
            failures.append(f"RVA range start 0x{start_rva:06x} failed valid instruction decode")
            range_ok = False
        if end_rva not in insn_addrs or insn_addrs[end_rva].mnemonic == "int3":
            failures.append(f"RVA range end 0x{end_rva:06x} (in 0x{start_rva:06x}..0x{end_rva:06x}) is mid-instruction or invalid")
            range_ok = False
    if range_ok:
        print(f"[PASS] Verified {len(text_ranges)} .text RVA ranges decode cleanly at start and end boundaries")

    if failures:
        print("\nFAILURES:")
        for item in failures:
            print(f"  - {item}")
        return 1

    print("\nALL CATALOG VERIFICATION CHECKS PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
