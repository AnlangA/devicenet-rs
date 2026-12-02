# Run from Windows with Cargo, Clang/LLD and the MSVC SDK available.
# -CortexM0 also requires the active Rust toolchain's thumbv6m-none-eabi target.
param([switch]$CortexM0, [switch]$PackageSdk)
$ErrorActionPreference = 'Stop'

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE"
    }
}

Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $ffi = 'crates/devicenet-ffi'
    $out = 'target/ffi-check'
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $cases = @('examples/scanner.c', 'examples/smoke.c', 'examples/group2_session.c',
               'examples/ucmm_session.c', 'tests/c/profile_v2.c', 'tests/c/persistence.c',
               'tests/c/explicit_fragments.c', 'tests/c/product_identity.c', 'tests/c/profile_v3.c',
               'tests/c/predefined_io.c', 'tests/c/scanner_mesh.c', 'tests/c/scanner_ack.c',
               'tests/c/scanner_local.c')
    $common = @('-std=c11', '-Wall', '-Wextra', '-Werror', "-I$ffi/include",
                '-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC')
    $cargoArgs = @('rustc', '--locked', '-p', 'devicenet-ffi', '--release', '--all-features')
    $archiveArgs = @('--crate-type', 'staticlib', '--', '--cfg', 'devicenet_staticlib')
    Invoke-Checked cargo ($cargoArgs + $archiveArgs)
    foreach ($case in $cases + 'tests/c/profile_v1_guard.c') {
        $name = [IO.Path]::GetFileNameWithoutExtension($case)
        $exe = "$out/$name.exe"
        Invoke-Checked clang ($common + @('-fuse-ld=lld', "$ffi/$case",
                                         'target/release/devicenet_ffi.lib', '-o', $exe))
        Invoke-Checked (Resolve-Path $exe).Path @()
    }

    if ($CortexM0 -or $PackageSdk) {
        $triple = 'thumbv6m-none-eabi'
        Invoke-Checked cargo ($cargoArgs + @('--target', $triple) + $archiveArgs)
        foreach ($case in $cases) {
            $name = [IO.Path]::GetFileNameWithoutExtension($case)
            $obj = "$out/$name.o"
            $elf = "$out/$name.elf"
            Invoke-Checked clang ($common + @("--target=$triple", '-mcpu=cortex-m0', '-mthumb',
                            '-ffreestanding', '-fno-builtin', '-Os', '-c', "$ffi/$case", '-o', $obj))
            Invoke-Checked ld.lld @('--gc-sections', '--no-undefined', '--entry=main', $obj,
                                    "target/$triple/release/libdevicenet_ffi.a", '-o', $elf)
            $symbols = Invoke-Checked llvm-nm @('--defined-only', $elf)
            if ($symbols -match '__rust_(alloc|realloc|dealloc)|\s(malloc|calloc|realloc|free)$') {
                throw "$elf links a heap allocator"
            }
            Invoke-Checked llvm-size @($elf)
        }
    }

    if ($PackageSdk) {
        $metadata = (Invoke-Checked cargo @('metadata','--no-deps','--format-version','1','--locked')) | ConvertFrom-Json
        $version = ($metadata.packages | Where-Object name -eq 'devicenet-ffi').version
        $package = "target/devicenet-$version-c-sdk"
        $winLib = "$package/lib/x86_64-pc-windows-msvc"
        $armLib = "$package/lib/thumbv6m-none-eabi"
        New-Item -ItemType Directory -Force -Path "$package/include","$package/examples",$winLib,$armLib | Out-Null
        Copy-Item -Path "$ffi/include/*.h" -Destination "$package/include" -Force
        Copy-Item -Path "$ffi/examples/*.c" -Destination "$package/examples" -Force
        foreach ($example in @('profile_v3.c', 'predefined_io.c', 'scanner_mesh.c', 'product_identity.c')) {
            Copy-Item -LiteralPath "$ffi/tests/c/$example" -Destination "$package/examples" -Force
        }
        Copy-Item -LiteralPath 'target/release/devicenet_ffi.lib' -Destination $winLib -Force
        Copy-Item -LiteralPath "target/$triple/release/libdevicenet_ffi.a" -Destination $armLib -Force
        Copy-Item -LiteralPath "$ffi/SDK.md" -Destination "$package/README.md" -Force
        Compress-Archive -Path "$package/*" -DestinationPath "$package.zip" -Force
        Write-Output (Resolve-Path "$package.zip").Path
    }
} finally {
    Pop-Location
}
