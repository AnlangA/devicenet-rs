# Generates standard CIP, Semiconductor, MFC, and EMFC C enum headers via cbindgen CLI.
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
        @{ Crate = 'crates/devicenet-core'; Config = 'crates/devicenet-ffi/cbindgen/cip.toml'; Output = 'crates/devicenet-ffi/include/devicenet_cip.h' },
        @{ Crate = 'crates/cip-semiconductor-objects'; Config = 'crates/devicenet-ffi/cbindgen/semiconductor.toml'; Output = 'crates/devicenet-ffi/include/devicenet_semiconductor.h' },
        @{ Crate = 'crates/devicenet-mfc'; Config = 'crates/devicenet-ffi/cbindgen/mfc.toml'; Output = 'crates/devicenet-ffi/include/devicenet_mfc.h' },
        @{ Crate = 'crates/devicenet-emfc'; Config = 'crates/devicenet-ffi/cbindgen/emfc.toml'; Output = 'crates/devicenet-ffi/include/devicenet_emfc.h' }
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
            $raw = & cbindgen --quiet --config $t.Config --lockfile Cargo.lock --metadata $metaTmp $t.Crate
            if ($LASTEXITCODE -ne 0) {
                throw "cbindgen failed for $($t.Crate) with exit code $LASTEXITCODE"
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
