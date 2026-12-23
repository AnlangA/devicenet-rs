<#
.SYNOPSIS
    Verify the Rust workspace and the Windows / Cortex-M SDK without a CAN adapter.
.DESCRIPTION
    Requires Cargo with clippy, rustfmt, Rust 1.88.0, thumbv6m-none-eabi and
    thumbv7em-none-eabihf. Embedded also needs cbindgen, Clang/LLD, the MSVC
    SDK and Python with Unicorn. Output is under target/ffi-check.

    Resource ceilings are in bytes. Initial Flash budgets use the release
    matrix (rustc 7608eb7b0) plus 10%, rounded up to KiB. Static RAM allows
    64 bytes above the fixed fixtures. The 3072-byte stack limit covers the
    observed 2356-byte M0 peak with headroom. Confirm production memory
    requirements separately, including application callbacks and interrupts.
.EXAMPLE
    pwsh -File scripts/verify.ps1
.EXAMPLE
    pwsh -File scripts/verify.ps1 -Stage Embedded -Budget scripts/resource-budget.json
#>

#requires -Version 7.0
param(
    [ValidateSet('All', 'Rust', 'Embedded')]
    [string] $Stage = 'All',
    [string] $Budget = (Join-Path $PSScriptRoot 'resource-budget.json')
)
$ErrorActionPreference = 'Stop'

function Invoke-VerificationStep([string] $Program, [string[]] $Arguments) {
    Write-Host "> $Program $Arguments"
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program $Arguments failed with exit code $LASTEXITCODE"
    }
}

if ($Stage -ne 'Rust') {
    $Budget = (Resolve-Path -LiteralPath $Budget).Path
    Get-Command cbindgen, clang, clang++, ld.lld, llvm-nm, llvm-size | Out-Null
    Invoke-VerificationStep python @('-c', 'import unicorn')
}

$savedTarget = $env:CARGO_TARGET_DIR
$savedDocs = $env:RUSTDOCFLAGS
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    if ($Stage -ne 'Embedded') {
        Invoke-VerificationStep cargo @('fmt', '--all', '--', '--check')
        $workspace = @('--workspace', '--locked')
        foreach ($mode in @('default', '--no-default-features', '--all-features')) {
            $options = $workspace
            if ($mode -ne 'default') { $options += $mode }
            Invoke-VerificationStep cargo (@('clippy', '--all-targets') + $options + @('--', '-D', 'warnings'))
            Invoke-VerificationStep cargo (@('test') + $options)
            if ($mode -ne 'default') {
                $env:RUSTDOCFLAGS = "$savedDocs -D warnings -D missing-docs -D rustdoc::all".Trim()
                Invoke-VerificationStep cargo (@('doc', '--no-deps') + $options)
                $env:RUSTDOCFLAGS = $savedDocs
                foreach ($target in @('thumbv6m-none-eabi', 'thumbv7em-none-eabihf')) {
                    Invoke-VerificationStep cargo (@('check', '--target', $target) + $options)
                }
            }
        }
        Invoke-VerificationStep cargo (@('+1.88.0', 'test', '--all-features') + $workspace)
        Invoke-VerificationStep cargo @('check', '-p', 'devicenet-ffi', '--no-default-features',
            '--features', 'host', '--target', 'thumbv7em-none-eabihf', '--locked')

        # Check feature isolation separately from Cargo's workspace feature unification.
        foreach ($transport in @('group2-only', 'ucmm', 'group2-only,ucmm')) {
            foreach ($extra in @('', 'poll', 'bit-strobe', 'multicast-poll', 'cos', 'cyclic',
                'poll,bit-strobe', 'poll,multicast-poll', 'poll,bit-strobe,multicast-poll',
                'multiple-service-packet', 'cos,cyclic')) {
                $features = if ($extra) { "$transport,$extra" } else { $transport }
                Invoke-VerificationStep cargo @('clippy', '-p', 'devicenet-device', '--lib',
                    '--locked', '--no-default-features', '--features', $features, '--', '-D', 'warnings')
            }
        }
    }
    if ($Stage -ne 'Rust') {
        # The C linker in test-ffi.ps1 references the workspace target tree.
        $env:CARGO_TARGET_DIR = Join-Path (Get-Location) 'target'
        Invoke-VerificationStep pwsh @('-NoProfile', '-File', 'scripts/test-ffi.ps1', '-CortexM0')
        Invoke-VerificationStep python @('scripts/test-cortex-m0.py', '--budget', $Budget)
    }
} finally {
    $env:CARGO_TARGET_DIR = $savedTarget
    $env:RUSTDOCFLAGS = $savedDocs
    Pop-Location
}
