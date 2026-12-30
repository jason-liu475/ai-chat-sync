#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Target,
    [string]$Zig = 'target\zig-tool\ziglang\zig.exe',
    [int]$Jobs = 6,
    [switch]$BuildTests
)
# Helper for cross builds from Windows. Run in a fresh pwsh process in the crate root.
$ErrorActionPreference = 'Stop'
$targets = @{
    'x86_64-unknown-linux-musl' = 'x86_64-linux-musl'
    'aarch64-unknown-linux-musl' = 'aarch64-linux-musl'
    'armv7-unknown-linux-musleabihf' = 'arm-linux-musleabihf'
    'i686-unknown-linux-musl' = 'x86-linux-musl'
    'aarch64-apple-darwin' = 'aarch64-macos.11.0'
    'x86_64-apple-darwin' = 'x86_64-macos.10.12'
}
if (!$targets.ContainsKey($Target)) { throw 'Unsupported cross target' }
$env:CHAT_SYNC_TARGET = $targets[$Target]
$env:CHAT_SYNC_ZIG = (Resolve-Path -LiteralPath $Zig).Path
$env:ZIG_GLOBAL_CACHE_DIR = Join-Path $PWD 'target\zig-cache'
$bin = Join-Path $PWD "target\tooling\$Target"
New-Item -ItemType Directory -Path $bin -Force | Out-Null
$wrapper = Join-Path $bin 'zig-cc.exe'
$ar = Join-Path $bin 'zig-ar.exe'
if (!(Test-Path $wrapper) -or (Get-Item $wrapper).LastWriteTimeUtc -lt (Get-Item 'tools\zig-wrapper.rs').LastWriteTimeUtc) {
    rustc --edition=2024 tools/zig-wrapper.rs -o $wrapper
    if ($LASTEXITCODE) { throw 'wrapper build failed' }
    Copy-Item -LiteralPath $wrapper -Destination $ar -Force
}
$id = $Target.Replace('-','_')
$prefix = 'CARGO_TARGET_' + $id.ToUpperInvariant()
[Environment]::SetEnvironmentVariable("CC_$id", $wrapper)
[Environment]::SetEnvironmentVariable("AR_$id", $ar)
if ($Target.EndsWith('darwin')) {
    $env:MACOSX_DEPLOYMENT_TARGET = $env:CHAT_SYNC_TARGET.Split('.',2)[1]
    $env:SDKROOT = Join-Path (Split-Path $env:CHAT_SYNC_ZIG) 'lib\libc\darwin'
    [Environment]::SetEnvironmentVariable($prefix + '_LINKER', $wrapper)
} else {
    [Environment]::SetEnvironmentVariable($prefix + '_LINKER','rust-lld')
    # Rust's self-contained linker does not pull in a Zig UBSan runtime.
    if ($BuildTests) { [Environment]::SetEnvironmentVariable("CFLAGS_$id",'-fsanitize-trap=undefined') }
}
$opts = @('--locked','--offline','-j',"$Jobs",'--target',$Target,'--quiet')
# The static Linux packages deliberately exclude GTK and the desktop dependencies.
if ($Target.Contains('-linux-musl')) { $opts += '--no-default-features' }
if ($BuildTests) { cargo test --no-run @opts } else { cargo build --release @opts }
exit $LASTEXITCODE
