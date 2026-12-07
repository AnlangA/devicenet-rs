# Run from Windows with Cargo, Clang/LLD and the MSVC SDK available.
# -CortexM0 also requires thumbv6m-none-eabi and thumbv7em-none-eabihf Rust targets.
# -CortexM4 runs the Cortex-M4F (thumbv7em-none-eabihf) hard-float + -fshort-enums check.
param([switch]$CortexM0, [switch]$CortexM4, [switch]$PackageSdk)
$ErrorActionPreference = 'Stop'

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE"
    }
}

$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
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
        @{ Name = 'dev_only'; Header = 'devicenet.h'; Defines = @() },
        @{ Name = 'dev_mfc_emfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC') },
        @{ Name = 'dev_all'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC', '-DDN_ENABLE_HOST') },
        @{ Name = 'dev_mfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC') },
        @{ Name = 'dev_emfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_EMFC') },
        @{ Name = 'dev_host_only'; Header = 'devicenet_host.h'; Defines = @('-DDN_HOST_ONLY') }
    )
    foreach ($probe in $probeInputs) {
        $cPath = "$out/probe_$($probe.Name).c"
        [IO.File]::WriteAllText((Join-Path $root $cPath), "#include `"$($probe.Header)`"`nint probe_fn(void) { return DN_CIP_CLASS_IDENTITY; }`n", [Text.UTF8Encoding]::new($false))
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
               'tests/c/standard_enums.c', 'tests/c/custom_objects.c')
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

    if ($CortexM4 -or $CortexM0 -or $PackageSdk) {
        $m4Triple = 'thumbv7em-none-eabihf'
        $m4Out = "$out/cortex-m4"
        New-Item -ItemType Directory -Force -Path $m4Out | Out-Null
        Invoke-Checked cargo ($cargoArgs + @('--target', $m4Triple) + $archiveArgs)
        foreach ($m4Case in @('tests/c/cortex_m4_firmware.c', 'tests/c/switches_and_cal.c', 'tests/c/standard_enums.c', 'tests/c/custom_objects.c')) {
            $name = [IO.Path]::GetFileNameWithoutExtension($m4Case)
            $obj = "$m4Out/$name.o"
            $elf = "$m4Out/$name.elf"
            Invoke-Checked clang ($common + @("--target=$m4Triple", '-mcpu=cortex-m4', '-mthumb',
                            '-mfpu=fpv4-sp-d16', '-mfloat-abi=hard', '-fshort-enums',
                            '-ffreestanding', '-fno-builtin', '-Os', '-c', "$ffi/$m4Case", '-o', $obj))
            Invoke-Checked ld.lld @('--gc-sections', '--no-undefined', '--entry=main', $obj,
                                    "target/$m4Triple/release/libdevicenet_ffi.a", '-o', $elf)
            $symbols = Invoke-Checked llvm-nm @('--defined-only', $elf)
            if ($symbols -match '__rust_(alloc|realloc|dealloc)|\s(malloc|calloc|realloc|free)$') {
                throw "$elf links a heap allocator"
            }
            Invoke-Checked llvm-size @($elf)
        }
        # Also verify the trimmed H06-style EMFC-only staticlib feature set builds cleanly.
        Invoke-Checked cargo (@('rustc', '--locked', '-p', 'devicenet-ffi', '--release',
                                '--no-default-features', '--features', 'group2-only,poll,emfc',
                                '--target', $m4Triple) + $archiveArgs)
        $emfcSyms = Invoke-Checked llvm-nm @('--defined-only', "target/$m4Triple/release/libdevicenet_ffi.a")
        if ($emfcSyms -match '__rust_(alloc|realloc|dealloc)|\s(malloc|calloc|realloc|free)$') {
            throw "trimmed Cortex-M4F EMFC staticlib links a heap allocator"
        }
        # Rebuild full-features Cortex-M4F archive if packaging SDK.
        if ($PackageSdk) {
            Invoke-Checked cargo ($cargoArgs + @('--target', $m4Triple) + $archiveArgs)
        }
    }

    if ($PackageSdk) {
        $metadata = (Invoke-Checked cargo @('metadata','--no-deps','--format-version','1','--locked')) | ConvertFrom-Json
        $version = ($metadata.packages | Where-Object name -eq 'devicenet-ffi').version
        $package = "target/devicenet-$version-c-sdk"
        $winLib = "$package/lib/x86_64-pc-windows-msvc"
        $m0Lib = "$package/lib/thumbv6m-none-eabi"
        $m4Lib = "$package/lib/thumbv7em-none-eabihf"
        New-Item -ItemType Directory -Force -Path "$package/include","$package/examples",$winLib,$m0Lib,$m4Lib | Out-Null
        Copy-Item -Path "$ffi/include/*.h" -Destination "$package/include" -Force
        Copy-Item -Path "$ffi/examples/*.c" -Destination "$package/examples" -Force
        foreach ($example in @('profile_int.c', 'profile_real.c', 'switches_and_cal.c', 'predefined_io.c', 'scanner_mesh.c', 'product_identity.c')) {
            Copy-Item -LiteralPath "$ffi/tests/c/$example" -Destination "$package/examples" -Force
        }
        Copy-Item -LiteralPath 'target/release/devicenet_ffi.lib' -Destination $winLib -Force
        Copy-Item -LiteralPath 'target/thumbv6m-none-eabi/release/libdevicenet_ffi.a' -Destination $m0Lib -Force
        Copy-Item -LiteralPath 'target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a' -Destination $m4Lib -Force
        Copy-Item -LiteralPath "$ffi/SDK.md" -Destination "$package/README.md" -Force
        Compress-Archive -Path "$package/*" -DestinationPath "$package.zip" -Force
        Write-Output (Resolve-Path "$package.zip").Path
    }
} finally {
    Pop-Location
}
