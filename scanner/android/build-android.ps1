param(
    [string[]]$Abis = @('arm64-v8a', 'armeabi-v7a', 'x86_64'),
    [int]$Api = 26,
    [switch]$RefreshLock
)

$ErrorActionPreference = 'Stop'

function Check([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed: $LASTEXITCODE" }
}

if (-not $env:ANDROID_NDK_HOME) {
    $sdkNdk = Join-Path $env:LOCALAPPDATA 'Android\Sdk\ndk'
    if (Test-Path $sdkNdk) {
        $latest = Get-ChildItem $sdkNdk -Directory | Sort-Object Name -Descending | Select-Object -First 1
        if ($latest) {
            $env:ANDROID_NDK_HOME = $latest.FullName
            Write-Host "Using detected ANDROID_NDK_HOME=$($env:ANDROID_NDK_HOME)"
        }
    }
}
if (-not $env:ANDROID_NDK_HOME -or -not (Test-Path $env:ANDROID_NDK_HOME)) {
    throw "ANDROID_NDK_HOME is not set or does not exist. Install Android NDK r28+ and set ANDROID_NDK_HOME."
}

$jni = Join-Path $PSScriptRoot 'jni'
$out = Join-Path $PSScriptRoot '../../out/scanner'
$modules = Join-Path $PSScriptRoot '../modules'
$env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot '../../out/scanner-target'
$readelf = Get-ChildItem (Join-Path $env:ANDROID_NDK_HOME 'toolchains\llvm\prebuilt') -Recurse -Filter 'llvm-readelf*' -ErrorAction SilentlyContinue | Select-Object -First 1

Push-Location $jni
try {
    if ($RefreshLock) {
        Check 'cargo' @('generate-lockfile')
    } elseif (-not (Test-Path Cargo.lock)) {
        throw "Missing android/jni/Cargo.lock. Pass -RefreshLock to generate/update it."
    }

    foreach ($abi in $Abis) {
        $target = switch ($abi) {
            'arm64-v8a' { 'aarch64-linux-android' }
            'armeabi-v7a' { 'armv7-linux-androideabi' }
            'x86_64' { 'x86_64-linux-android' }
            'x86' { 'i686-linux-android' }
            default { throw "Unknown ABI $abi" }
        }
        Check 'rustup' @('target', 'add', $target)
        Check 'cargo' @('ndk', '-t', $abi, '-P', "$Api", '-o', $out, 'build', '--locked', '--release')
        $so = Join-Path $out "$abi/libplugin_analyzer_android.so"
        if (-not (Test-Path $so)) { throw "Missing $so" }
        $size = (Get-Item $so).Length
        $hash = (Get-FileHash -Algorithm SHA256 $so).Hash
        Write-Host "$abi`: $size bytes | SHA256=$hash"

        if ($readelf -and ($abi -eq 'arm64-v8a' -or $abi -eq 'x86_64')) {
            $phdrs = & $readelf.FullName -l $so
            $loads = $phdrs | Select-String '^\s*LOAD\s'
            foreach ($line in $loads) {
                if ($line.Line -notmatch '0x4000\s*$') {
                    throw "ELF LOAD segment in $so is not 16 KiB (0x4000) aligned: $($line.Line)"
                }
            }
            Write-Host "  16 KiB PT_LOAD alignment verified via llvm-readelf."
        }
        $dir = New-Item -ItemType Directory -Force -Path (Join-Path $modules $abi)
        $digest = $hash.ToLowerInvariant()
        Copy-Item -LiteralPath $so -Destination (Join-Path $dir.FullName "$digest.so")
        Write-Host "$abi=$digest"
    }
} finally {
    Pop-Location
}
