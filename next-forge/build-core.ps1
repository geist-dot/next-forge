# Build the private fork without touching the installed Codex executable.
[CmdletBinding()]
param([switch]$Offline,[switch]$Optimize,[int]$Jobs=2,[string]$Vendor,[switch]$VerifyOnly)
$ErrorActionPreference="Stop"
Set-Location -LiteralPath $PSScriptRoot
$revision=git -C upstream rev-parse HEAD
if ($revision -ne '50c90d2e9294930c2a5ee77eb106498f1e2a096e') { throw "Incorrect base revision $revision" }
if (-not $Vendor) {
    $Vendor=Join-Path $env:APPDATA 'npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc'
}
$package=Get-Content -LiteralPath (Join-Path $Vendor 'codex-package.json') -Raw | ConvertFrom-Json
if ($package.version -ne '0.177.4' -or $package.target -ne 'x86_64-pc-windows-msvc') {throw 'Wrong helper version'}
if (-not (Test-Path -LiteralPath 'core-deps/v8/Cargo.toml')){throw 'Prepare core-deps/v8 first. See README.md.'}
$env:RUSTY_V8_ARCHIVE=Join-Path $PSScriptRoot 'core-deps/rusty_v8_ptrcomp_sandbox_release_x86_64-pc-windows-msvc.lib.gz'
$env:RUSTY_V8_SRC_BINDING_PATH=Join-Path $PSScriptRoot 'core-deps/src_binding_ptrcomp_sandbox_release_x86_64-pc-windows-msvc.rs'
foreach ($file in @($env:RUSTY_V8_ARCHIVE,$env:RUSTY_V8_SRC_BINDING_PATH)) {
    $expected=(Get-Content -LiteralPath 'upstream/third_party/v8/rusty_v8_152_2_0.sha256' | Where-Object { $_.EndsWith("  "+[IO.Path]::GetFileName($file)) })
    if (-not $expected -or $expected.Split(' ')[0] -ne (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash) { throw "V8 hash mismatch $file" }
}
$cmake="C:/Program Files (x86)/Microsoft Visual Studio/2022/BuildTools/Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin"
if(Test-Path -LiteralPath $cmake){$env:PATH=$cmake+';'+$env:PATH}
$env:CARGO_NET_GIT_FETCH_WITH_CLI='true'
$env:CARGO_PROFILE_DEV_DEBUG="0"
$env:CARGO_INCREMENTAL="0"
$env:CARGO_HTTP_MULTIPLEXING="false"
$env:CARGO_BUILD_JOBS="$Jobs"
$env:CARGO_TARGET_DIR=Join-Path $PSScriptRoot 'core-target'
$buildOptions=@('+stable','build','--locked','-p','codex-cli','--bin','codex')
$profile='debug'
if($Optimize){$buildOptions+='--release'; $profile='release'}
if($Offline){$buildOptions+='--offline'}
Push-Location -LiteralPath 'upstream/codex-rs'
try {
    cargo @buildOptions
    if($LASTEXITCODE){throw 'Core build failed'}
} finally {Pop-Location}
if ($VerifyOnly) {
    $built=(Get-FileHash -LiteralPath "core-target/$profile/codex.exe").Hash
    if ($built -ne (Get-FileHash -LiteralPath "dist/engine/bin/codex.exe").Hash){throw 'Executable mismatch'}
    Write-Output "Verified $built"
    return
}
$dirs=@('dist/engine/bin','dist/engine/codex-path','dist/engine/codex-resources')
New-Item -ItemType Directory -Force -Path $dirs | Out-Null
Copy-Item -LiteralPath 'upstream/LICENSE','upstream/NOTICE' -Destination 'dist/engine'
foreach($rel in @('codex-package.json','bin/codex-code-mode-host.exe','codex-path/rg.exe','codex-resources/codex-command-runner.exe','codex-resources/codex-windows-sandbox-setup.exe')){
    Copy-Item -LiteralPath (Join-Path $Vendor $rel) -Destination (Join-Path 'dist/engine' $rel)
}
Copy-Item -LiteralPath "core-target/$profile/codex.exe" -Destination 'dist/engine/bin/codex.exe'
& ./dist/engine/bin/codex.exe --version
if ($LASTEXITCODE){ throw 'CLI check failed' }

