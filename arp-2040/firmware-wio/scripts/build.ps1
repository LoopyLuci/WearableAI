# Builds (and optionally flashes) the Wio Terminal firmware with arduino-cli.
#   ./build.ps1              # sync shared core + compile
#   ./build.ps1 -Flash       # compile + upload to the attached board
#   ./build.ps1 -Port COM21  # choose the serial port
param(
    [string]$Port = 'COM21',
    [switch]$Flash,
    [switch]$SkipSync
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$sketch = Join-Path $here '..\wio_terminal'
$shared = $sketch
if (-not $SkipSync) {
    & (Join-Path $here 'sync-shared-core.ps1')
}
$fqbn = 'Seeeduino:samd:seeed_wio_terminal'
$compileArgs = @(
    'compile', '--fqbn', $fqbn,
    '--build-property', "compiler.cpp.extra_flags=-I$shared",
    '--build-property', "compiler.c.extra_flags=-I$shared",
    $sketch
)
& arduino-cli @compileArgs
if ($LASTEXITCODE -ne 0) { throw "compile failed ($LASTEXITCODE)" }
if ($Flash) {
    & arduino-cli upload -p $Port --fqbn $fqbn $sketch
    if ($LASTEXITCODE -ne 0) { throw "upload failed ($LASTEXITCODE)" }
    Write-Host "flashed to $Port"
}
