# Generates all 7 public C headers (protocol enums + core/profiles/host ABI) via cbindgen CLI.
# Requires cbindgen >= 0.29.0 (`cargo install cbindgen`).
param([switch]$Check)
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    if (-not (Get-Command cbindgen -ErrorAction SilentlyContinue)) {
        throw 'cbindgen CLI not found on PATH. Install with: cargo install cbindgen'
    }

    $targets = @(
        @{ Input = 'crates/devicenet-ffi/src/protocol_enums/cip.rs'; Config = 'crates/devicenet-ffi/cbindgen/cip.toml'; Output = 'crates/devicenet-ffi/include/devicenet_cip.h'; NeedsMeta = $false },
        @{ Input = 'crates/devicenet-ffi/src/protocol_enums/semiconductor.rs'; Config = 'crates/devicenet-ffi/cbindgen/semiconductor.toml'; Output = 'crates/devicenet-ffi/include/devicenet_semiconductor.h'; NeedsMeta = $false },
        @{ Input = 'crates/devicenet-ffi/src/protocol_enums/mfc.rs'; Config = 'crates/devicenet-ffi/cbindgen/mfc.toml'; Output = 'crates/devicenet-ffi/include/devicenet_mfc.h'; NeedsMeta = $false },
        @{ Input = 'crates/devicenet-ffi/src/protocol_enums/emfc.rs'; Config = 'crates/devicenet-ffi/cbindgen/emfc.toml'; Output = 'crates/devicenet-ffi/include/devicenet_emfc.h'; NeedsMeta = $false },
        @{ Input = 'crates/devicenet-ffi'; Config = 'crates/devicenet-ffi/cbindgen/core.toml'; Output = 'crates/devicenet-ffi/include/devicenet.h'; NeedsMeta = $true },
        @{ Input = 'crates/devicenet-ffi'; Config = 'crates/devicenet-ffi/cbindgen/profiles.toml'; Output = 'crates/devicenet-ffi/include/devicenet_profiles.h'; NeedsMeta = $true },
        @{ Input = 'crates/devicenet-ffi'; Config = 'crates/devicenet-ffi/cbindgen/host.toml'; Output = 'crates/devicenet-ffi/include/devicenet_host.h'; NeedsMeta = $true }
    )

    $metadataJson = (& cargo metadata --no-deps --format-version 1 --locked) | Out-String
    if ($LASTEXITCODE -ne 0) {
        throw "cargo metadata failed with exit code $LASTEXITCODE"
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'target') | Out-Null
    $metaTmp = Join-Path $root ("target\cbindgen-meta-" + [Guid]::NewGuid().ToString('N') + '.json')
    [IO.File]::WriteAllText($metaTmp, $metadataJson, [Text.UTF8Encoding]::new($false))
    try {
        foreach ($t in $targets) {
            if ($t.NeedsMeta) {
                $raw = & cbindgen --quiet --config $t.Config --lockfile Cargo.lock --metadata $metaTmp $t.Input
            } else {
                $raw = & cbindgen --quiet --config $t.Config $t.Input
            }
            if ($LASTEXITCODE -ne 0) {
                throw "cbindgen failed for $($t.Output) with exit code $LASTEXITCODE"
            }
            $normalized = ($raw -join "`n") -replace "`r`n", "`n"
            # Remove trailing commas in C enum declarations for maximum C89/C99/C11 pedantic hygiene.
            $normalized = [Regex]::Replace($normalized, ',(\n\};)', '$1')
            # Collapse runs of more than 2 blank lines left by ignored private/const items.
            $normalized = [Regex]::Replace($normalized, "\n{3,}", "`n`n")
            $normalized = $normalized.TrimEnd("`r", "`n") + "`n"

            if ($Check) {
                if (-not (Test-Path -LiteralPath $t.Output)) {
                    throw "Missing generated header: $($t.Output). Run scripts/gen-headers.ps1."
                }
                $existing = ([IO.File]::ReadAllText((Resolve-Path $t.Output).Path)) -replace "`r`n", "`n"
                if ($existing -ne $normalized) {
                    throw "Stale generated header: $($t.Output). Run scripts/gen-headers.ps1."
                }
            } else {
                [IO.File]::WriteAllText((Join-Path $root $t.Output), $normalized, [Text.UTF8Encoding]::new($false))
                Write-Output "Generated $($t.Output)"
            }
        }
    } finally {
        Remove-Item -LiteralPath $metaTmp -Force -ErrorAction SilentlyContinue
    }
} finally {
    Pop-Location
}
