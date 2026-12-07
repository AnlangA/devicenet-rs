# Configure Zed LSP jump support (rust-analyzer + clangd) for this workspace.
param(
    [ValidateSet('host', 'cortex-m0', 'cortex-m4')]
    [string]$Target = 'host',
    [switch]$Verify
)
$ErrorActionPreference = 'Stop'

function Require-Command([string]$Name) {
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if (-not $cmd) {
        throw "Required tool '$Name' was not found on PATH."
    }
    return $cmd.Source
}

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE"
    }
}

Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $tools = @('python', 'cargo', 'rust-analyzer', 'clang', 'clangd')
    foreach ($tool in $tools) {
        $resolved = Require-Command $tool
        Write-Host "[tool] $tool => $resolved"
    }

    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        $installed = & rustup component list --installed 2>$null
        $missing = @()
        if (-not ($installed -match '^rust-src$')) {
            $missing += 'rust-src'
        }
        if (-not ($installed -match '^rust-analyzer')) {
            $missing += 'rust-analyzer'
        }
        if ($missing.Count -gt 0) {
            Write-Warning ("Missing rustup component(s): {0}. Install with: rustup component add {1}" -f ($missing -join ', '), ($missing -join ' '))
        } else {
            Write-Host "[rustup] rust-src and rust-analyzer components are installed"
        }
    }

    Invoke-Checked python @('scripts/gen-compile-commands.py', '--target', $Target)

    if ($Verify) {
        $clangdChecks = @(
            'crates/devicenet-ffi/tests/c/switches_and_cal.c',
            'crates/devicenet-ffi/examples/group2_session.c',
            'crates/devicenet-ffi/include/devicenet.h',
            'crates/devicenet-ffi/include/devicenet_profiles.h',
            'crates/devicenet-ffi/include/devicenet_host.h'
        )
        foreach ($rel in $clangdChecks) {
            $full = (Resolve-Path $rel).Path
            $output = & clangd --compile-commands-dir=.zed "--check=$full" 2>&1
            $code = $LASTEXITCODE
            $diagErrors = $output | Where-Object { $_ -match '^E\[' -and $_ -notmatch '^E\[[^\]]+\]\s+tweak:' }
            if ($diagErrors -or ($code -ne 0 -and -not ($output | Where-Object { $_ -match '^E\[[^\]]+\]\s+tweak:' }))) {
                $output | ForEach-Object { Write-Host $_ }
                throw "clangd --check failed for $rel (exit=$code, errors=$($diagErrors.Count))"
            }
            Write-Host "[clangd --check] OK $rel (0 diagnostic errors)"
        }

        Invoke-Checked python @('scripts/gen-compile-commands.py', '--target', $Target, '--verify')
    }

    Write-Host ""
    Write-Host "Zed LSP setup complete (target=$Target)."
    Write-Host "If Zed is already open on this workspace, run 'editor: restart language servers' from the Command Palette."
} finally {
    Pop-Location
}
