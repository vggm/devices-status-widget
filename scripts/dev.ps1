# Build and test inside the "dsw-build" Docker image (Rust on Linux, cross-compiling to Windows).
#   .\scripts\dev.ps1 image                    build the Docker image (first time only)
#   .\scripts\dev.ps1 test     [-Package x]    Linux tests (platform-independent logic)
#   .\scripts\dev.ps1 checkwin [-Package x]    clippy for the Windows target (includes cfg(windows) code)
#   .\scripts\dev.ps1 wintest  [-Package x]    build the tests for Windows and run them on this PC
#   .\scripts\dev.ps1 build                    release exe in dist\devices-status-widget.exe
# -Slot gives each parallel job its own target directory (one Docker volume per slot).
param(
    [Parameter(Position = 0)][ValidateSet('image', 'test', 'checkwin', 'wintest', 'build')][string]$Cmd = 'test',
    [string]$Package = '',
    [string]$Slot = 'main'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$image = 'dsw-build'
$win = 'x86_64-pc-windows-gnu'
$pkg = if ($Package) { "-p $Package" } else { '--workspace' }

function Invoke-Cargo([string]$script) {
    docker run --rm `
        -v "${root}:/work" `
        -v dsw-cargo-registry:/usr/local/cargo/registry `
        -v dsw-cargo-git:/usr/local/cargo/git `
        -v "dsw-target-${Slot}:/target" `
        $image bash -c $script
    if ($LASTEXITCODE -ne 0) { throw "cargo failed (exit code $LASTEXITCODE)" }
}

switch ($Cmd) {
    'image' { docker build -t $image "$root\docker"; if ($LASTEXITCODE -ne 0) { throw 'docker build failed' } }
    'test' { Invoke-Cargo "cargo test $pkg 2>&1" }
    'checkwin' { Invoke-Cargo "cargo clippy --target $win $pkg --all-targets 2>&1" }
    'build' {
        Invoke-Cargo ("cargo build --release --target $win -p devices-status-widget 2>&1 && mkdir -p /work/dist " +
            "&& cp /target/$win/release/devices-status-widget.exe /work/dist/")
        Get-Item "$root\dist\devices-status-widget.exe" | Select-Object FullName, Length
    }
    'wintest' {
        $out = "/work/dist/wintest/$Slot"
        Invoke-Cargo ("rm -rf $out && mkdir -p $out && cargo test --target $win $pkg --no-run --message-format=json 2>/dev/null " +
            "| grep -o '`"executable`":`"[^`"]*`"' | cut -d'`"' -f4 | xargs -r -I{} cp {} $out/")
        $failed = 0
        foreach ($exe in Get-ChildItem "$root\dist\wintest\$Slot\*.exe") {
            Write-Host "== $($exe.Name)"
            & $exe.FullName --test-threads=1
            if ($LASTEXITCODE -ne 0) { $failed++ }
        }
        if ($failed) { throw "$failed Windows test executable(s) failed" }
    }
}
