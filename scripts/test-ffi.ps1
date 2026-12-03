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

    if (Get-Command cbindgen -ErrorAction SilentlyContinue) {
        Invoke-Checked pwsh @('-File', 'scripts/gen-headers.ps1', '-Check')
    }

    # Strict standalone and combined C99 / C11 / C++17 header probes.
    $probeInputs = @(
        @{ Name = 'cip_only'; Header = 'devicenet_cip.h'; Defines = @() },
        @{ Name = 'semi_only'; Header = 'devicenet_semiconductor.h'; Defines = @() },
        @{ Name = 'mfc_only'; Header = 'devicenet_mfc.h'; Defines = @() },
        @{ Name = 'emfc_only'; Header = 'devicenet_emfc.h'; Defines = @() },
        @{ Name = 'dev_mfc_emfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC') },
        @{ Name = 'dev_mfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC') },
        @{ Name = 'dev_emfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_EMFC') },
        @{ Name = 'dev_host_only'; Header = 'devicenet.h'; Defines = @('-DDN_HOST_ONLY') }
    )
    foreach ($probe in $probeInputs) {
        $cPath = "$out/probe_$($probe.Name).c"
        [IO.File]::WriteAllText($cPath, "#include `"$($probe.Header)`"`nint probe_fn(void) { return DN_CIP_CLASS_IDENTITY; }`n", [Text.UTF8Encoding]::new($false))
        foreach ($stdFlag in @('-std=c99', '-std=c11')) {
            Invoke-Checked clang (@($stdFlag, '-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-fsyntax-only', "-I$ffi/include") + $probe.Defines + @($cPath))
        }
        if (Get-Command clang++ -ErrorAction SilentlyContinue) {
            Invoke-Checked clang++ (@('-x', 'c++', '-std=c++17', '-Wall', '-Wextra', '-Werror', '-fsyntax-only', "-I$ffi/include") + $probe.Defines + @($cPath))
        }
    }

    $cases = @('examples/scanner.c', 'examples/smoke.c', 'examples/group2_session.c',
               'examples/ucmm_session.c', 'tests/c/persistence.c',
               'tests/c/explicit_fragments.c', 'tests/c/product_identity.c',
               'tests/c/profile_int.c', 'tests/c/profile_real.c', 'tests/c/profile_isolation.c',
               'tests/c/predefined_io.c', 'tests/c/scanner_mesh.c', 'tests/c/scanner_ack.c',
               'tests/c/scanner_local.c', 'tests/c/session_fragments.c',
               'tests/c/cortex_m4_firmware.c', 'tests/c/switches_and_cal.c',
               'tests/c/standard_enums.c')
    $common = @('-std=c11', '-Wall', '-Wextra', '-Werror', "-I$ffi/include",
                '-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC')
    $cargoArgs = @('rustc', '--locked', '-p', 'devicenet-ffi', '--release', '--all-features')
    $archiveArgs = @('--crate-type', 'staticlib', '--', '--cfg', 'devicenet_staticlib')
    Invoke-Checked cargo ($cargoArgs + $archiveArgs)
    foreach ($case in $cases) {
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
        foreach ($example in @('profile_int.c', 'profile_real.c', 'switches_and_cal.c', 'predefined_io.c', 'scanner_mesh.c', 'product_identity.c')) {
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
