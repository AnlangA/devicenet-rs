"""Generate `.zed/compile_commands.json` for C11 FFI sources and optionally verify
live LSP go-to-definition (`textDocument/definition`) for both `rust-analyzer` and `clangd`.
"""
from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[1]
FFI_ROOT = REPO_ROOT / "crates" / "devicenet-ffi"
INCLUDE_DIR = FFI_ROOT / "include"
DEFAULT_OUTPUT = REPO_ROOT / ".zed" / "compile_commands.json"
ZED_SETTINGS = REPO_ROOT / ".zed" / "settings.json"

TARGET_FLAGS: dict[str, list[str]] = {
    "host": [],
    "cortex-m0": [
        "--target=thumbv6m-none-eabi",
        "-mcpu=cortex-m0",
        "-mthumb",
        "-ffreestanding",
        "-fno-builtin",
        "-Os",
    ],
    "cortex-m4": [
        "--target=thumbv7em-none-eabihf",
        "-mcpu=cortex-m4",
        "-mthumb",
        "-mfpu=fpv4-sp-d16",
        "-mfloat-abi=hard",
        "-ffreestanding",
        "-fno-builtin",
        "-Os",
    ],
}


def build_compile_commands(target: str) -> list[dict[str, Any]]:
    compiler = shutil.which("clang") or "clang"
    sources = sorted(FFI_ROOT.rglob("*.c"))
    if not sources:
        raise RuntimeError(f"No C source files found under {FFI_ROOT}")

    extra_target_flags = TARGET_FLAGS[target]
    entries: list[dict[str, Any]] = []
    for src in sources:
        obj = REPO_ROOT / "target" / "ffi-check" / f"{src.stem}.o"
        arguments = [
            compiler,
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            f"-I{INCLUDE_DIR}",
            "-DDN_ENABLE_MFC",
            "-DDN_ENABLE_EMFC",
            "-DDN_ENABLE_HOST",
            *extra_target_flags,
            "-c",
            str(src),
            "-o",
            str(obj),
        ]
        entries.append(
            {
                "directory": str(REPO_ROOT),
                "file": str(src),
                "arguments": arguments,
                "output": str(obj),
            }
        )
    return entries


def write_compile_commands(output: Path, target: str) -> int:
    entries = build_compile_commands(target)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(
        json.dumps(entries, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    print(f"Generated {output} ({len(entries)} C translation units, target={target})")
    return len(entries)


def _send_lsp(proc: subprocess.Popen[bytes], payload: dict[str, Any]) -> None:
    assert proc.stdin is not None
    raw = json.dumps(payload).encode("utf-8")
    header = f"Content-Length: {len(raw)}\r\n\r\n".encode("ascii")
    proc.stdin.write(header + raw)
    proc.stdin.flush()


def _recv_lsp(proc: subprocess.Popen[bytes]) -> dict[str, Any] | None:
    assert proc.stdout is not None
    headers: dict[str, str] = {}
    while True:
        line = proc.stdout.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        key, _, val = line.decode("ascii", errors="replace").partition(":")
        headers[key.strip().lower()] = val.strip()
    length_raw = headers.get("content-length")
    if not length_raw:
        return None
    body = proc.stdout.read(int(length_raw))
    if not body:
        return None
    return json.loads(body.decode("utf-8"))


def _file_uri(path: Path) -> str:
    return path.resolve().as_uri()


def _find_symbol_position(path: Path, symbol: str) -> tuple[int, int]:
    pattern = re.compile(rf"\b{re.escape(symbol)}\b")
    in_block_comment = False
    for line_idx, line in enumerate(path.read_text(encoding="utf-8").splitlines()):
        stripped = line.lstrip()
        if in_block_comment:
            if "*/" in stripped:
                in_block_comment = False
            continue
        if stripped.startswith("/*"):
            if "*/" not in stripped:
                in_block_comment = True
            continue
        if stripped.startswith("//") or stripped.startswith("*"):
            continue
        code_part = line.split("//", 1)[0]
        match = pattern.search(code_part)
        if match:
            return line_idx, match.start() + 1
    raise RuntimeError(f"Symbol {symbol!r} not found in {path}")


def _extract_uris(result: Any) -> list[str]:
    if not result:
        return []
    items = result if isinstance(result, list) else [result]
    uris: list[str] = []
    for item in items:
        if isinstance(item, dict):
            uri = item.get("uri") or item.get("targetUri")
            if isinstance(uri, str):
                uris.append(uri)
    return uris


def _shutdown_lsp(proc: subprocess.Popen[bytes], req_id: int) -> None:
    try:
        _send_lsp(proc, {"jsonrpc": "2.0", "id": req_id, "method": "shutdown", "params": None})
        _send_lsp(proc, {"jsonrpc": "2.0", "method": "exit", "params": None})
    except OSError:
        pass
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.terminate()
        proc.wait(timeout=5)


def verify_rust_analyzer(settings: dict[str, Any]) -> None:
    ra_exe = shutil.which("rust-analyzer")
    if not ra_exe:
        raise RuntimeError("rust-analyzer not found on PATH")

    init_opts = (
        settings.get("lsp", {})
        .get("rust-analyzer", {})
        .get("initialization_options", {})
    )
    proc = subprocess.Popen(
        [ra_exe],
        cwd=str(REPO_ROOT),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    req_id = 1
    try:
        _send_lsp(
            proc,
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "initialize",
                "params": {
                    "processId": None,
                    "rootUri": _file_uri(REPO_ROOT),
                    "capabilities": {"experimental": {"serverStatusNotification": True}},
                    "initializationOptions": init_opts,
                },
            },
        )
        deadline = time.monotonic() + 30.0
        quiescent = False
        while time.monotonic() < deadline:
            msg = _recv_lsp(proc)
            if msg is None:
                break
            if msg.get("id") == req_id:
                _send_lsp(proc, {"jsonrpc": "2.0", "method": "initialized", "params": {}})
            elif msg.get("method") == "experimental/serverStatus":
                params = msg.get("params", {})
                if params.get("health") == "error":
                    raise RuntimeError(f"rust-analyzer reported error status: {params}")
                if params.get("quiescent"):
                    quiescent = True
                    break
        if not quiescent:
            raise RuntimeError("Timed out waiting for rust-analyzer to become quiescent")

        checks = [
            (
                "crates/devicenet-ffi/src/device/emfc.rs",
                "DeviceCapabilities",
                ("cip-semiconductor-objects",),
            ),
            (
                "crates/devicenet-ffi/src/device/mfc.rs",
                "DEVICE_TYPE",
                ("crates/devicenet-mfc/src/lib.rs",),
            ),
            (
                "crates/devicenet-ffi/src/host/scanner.rs",
                "Scanner",
                ("crates/devicenet-host/src/scanner.rs",),
            ),
            (
                "crates/devicenet-ffi/src/host.rs",
                "HostPing",
                ("crates/devicenet-host/src/lib.rs",),
            ),
            (
                "crates/devicenet-device/tests/cos_cyclic.rs",
                "PredefinedConnection",
                ("crates/devicenet-device/src/capabilities.rs",),
            ),
            (
                "crates/devicenet-device/tests/ucmm_connection.rs",
                "DeviceMode",
                ("crates/devicenet-device/src/lib.rs",),
            ),
            (
                "crates/devicenet-ffi/src/lib.rs",
                "from_raw_parts",
                ("rustlib/src/rust/library/core/",),
            ),
        ]

        opened: set[str] = set()
        for rel_path, symbol, expected_parts in checks:
            full_path = REPO_ROOT / rel_path
            uri = _file_uri(full_path)
            if uri not in opened:
                _send_lsp(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "method": "textDocument/didOpen",
                        "params": {
                            "textDocument": {
                                "uri": uri,
                                "languageId": "rust",
                                "version": 1,
                                "text": full_path.read_text(encoding="utf-8"),
                            }
                        },
                    },
                )
                opened.add(uri)

            line_idx, char_idx = _find_symbol_position(full_path, symbol)
            req_id += 1
            _send_lsp(
                proc,
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "textDocument/definition",
                    "params": {
                        "textDocument": {"uri": uri},
                        "position": {"line": line_idx, "character": char_idx},
                    },
                },
            )
            result = None
            while True:
                msg = _recv_lsp(proc)
                if msg is None:
                    raise RuntimeError(f"rust-analyzer closed while resolving {rel_path}:{symbol}")
                if msg.get("id") == req_id:
                    if "error" in msg:
                        raise RuntimeError(f"rust-analyzer definition error: {msg['error']}")
                    result = msg.get("result")
                    break

            uris = _extract_uris(result)
            lowered = [u.lower() for u in uris]
            if not uris or not any(
                part.lower() in u for u in lowered for part in expected_parts
            ):
                raise RuntimeError(
                    f"[rust-analyzer] FAIL {rel_path}:{line_idx + 1} ({symbol}) => {uris} "
                    f"(expected one of {expected_parts})"
                )
            print(f"[rust-analyzer] OK {rel_path}:{line_idx + 1} ({symbol}) -> {uris[0]}")
    finally:
        _shutdown_lsp(proc, req_id + 1)


def verify_clangd(settings: dict[str, Any]) -> None:
    clangd_exe = shutil.which("clangd")
    if not clangd_exe:
        raise RuntimeError("clangd not found on PATH")

    clangd_args = (
        settings.get("lsp", {})
        .get("clangd", {})
        .get("binary", {})
        .get("arguments", [])
    )
    proc = subprocess.Popen(
        [clangd_exe, *clangd_args],
        cwd=str(REPO_ROOT),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    req_id = 1
    try:
        _send_lsp(
            proc,
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "initialize",
                "params": {
                    "processId": None,
                    "rootUri": _file_uri(REPO_ROOT),
                    "capabilities": {},
                },
            },
        )
        while True:
            msg = _recv_lsp(proc)
            if msg is None:
                raise RuntimeError("clangd closed during initialize")
            if msg.get("id") == req_id:
                _send_lsp(proc, {"jsonrpc": "2.0", "method": "initialized", "params": {}})
                break

        checks = [
            (
                "crates/devicenet-ffi/tests/c/switches_and_cal.c",
                "dn_switch_config_t",
                ("crates/devicenet-ffi/include/devicenet.h",),
            ),
            (
                "crates/devicenet-ffi/tests/c/switches_and_cal.c",
                "dn_sensor_calibration_t",
                ("crates/devicenet-ffi/include/devicenet_profiles.h",),
            ),
            (
                "crates/devicenet-ffi/examples/group2_session.c",
                "dn_group2_pending_tx",
                ("crates/devicenet-ffi/include/devicenet_host.h",),
            ),
            (
                "crates/devicenet-ffi/include/devicenet_profiles.h",
                "dn_device_storage_t",
                ("crates/devicenet-ffi/include/devicenet.h",),
            ),
        ]

        opened: set[str] = set()
        for rel_path, symbol, expected_parts in checks:
            full_path = REPO_ROOT / rel_path
            uri = _file_uri(full_path)
            if uri not in opened:
                _send_lsp(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "method": "textDocument/didOpen",
                        "params": {
                            "textDocument": {
                                "uri": uri,
                                "languageId": "c",
                                "version": 1,
                                "text": full_path.read_text(encoding="utf-8"),
                            }
                        },
                    },
                )
                opened.add(uri)

            line_idx, char_idx = _find_symbol_position(full_path, symbol)
            req_id += 1
            _send_lsp(
                proc,
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "textDocument/definition",
                    "params": {
                        "textDocument": {"uri": uri},
                        "position": {"line": line_idx, "character": char_idx},
                    },
                },
            )
            result = None
            while True:
                msg = _recv_lsp(proc)
                if msg is None:
                    raise RuntimeError(f"clangd closed while resolving {rel_path}:{symbol}")
                if msg.get("id") == req_id:
                    if "error" in msg:
                        raise RuntimeError(f"clangd definition error: {msg['error']}")
                    result = msg.get("result")
                    break

            uris = _extract_uris(result)
            lowered = [u.lower() for u in uris]
            if not uris or not any(
                part.lower() in u for u in lowered for part in expected_parts
            ):
                raise RuntimeError(
                    f"[clangd] FAIL {rel_path}:{line_idx + 1} ({symbol}) => {uris} "
                    f"(expected one of {expected_parts})"
                )
            print(f"[clangd] OK {rel_path}:{line_idx + 1} ({symbol}) -> {uris[0]}")
    finally:
        _shutdown_lsp(proc, req_id + 1)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Generate .zed/compile_commands.json and optionally verify Zed LSP go-to-definition."
    )
    parser.add_argument(
        "--target",
        choices=sorted(TARGET_FLAGS.keys()),
        default="host",
        help="Target compiler profile for clangd (default: host).",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=DEFAULT_OUTPUT,
        help=f"Output compile_commands.json path (default: {DEFAULT_OUTPUT}).",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Run live LSP textDocument/definition verification for rust-analyzer and clangd.",
    )
    args = parser.parse_args()

    write_compile_commands(args.output, args.target)
    if args.verify:
        if not ZED_SETTINGS.exists():
            raise RuntimeError(f"Missing Zed settings file: {ZED_SETTINGS}")
        settings = json.loads(ZED_SETTINGS.read_text(encoding="utf-8"))
        verify_rust_analyzer(settings)
        verify_clangd(settings)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:  # noqa: BLE001
        print(f"ERROR: {exc}", file=sys.stderr)
        raise SystemExit(1)
