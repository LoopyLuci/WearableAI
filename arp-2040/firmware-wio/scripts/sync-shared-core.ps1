# Copies the portable firmware core (command protocol, calibration, Monocypher)
# from the RP2040 firmware tree into wio_terminal/shared/, stamping the Wio
# firmware version into the copy. Run after any core change, before building.
$ErrorActionPreference = 'Stop'
$root = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$fw = Join-Path $root 'firmware'
$dst = Join-Path $PSScriptRoot '..\wio_terminal'

$files = @(
    @{ src = 'src\transport\CommandProtocol.cpp'; dst = 'CommandProtocol.cpp' },
    @{ src = 'include\transport\CommandProtocol.h'; dst = 'CommandProtocol.h' },
    @{ src = 'src\calibration\Calibration.cpp'; dst = 'Calibration.cpp' },
    @{ src = 'include\calibration\Calibration.h'; dst = 'Calibration.h' },
    @{ src = 'lib\monocypher\src\monocypher.c'; dst = 'monocypher.c' },
    @{ src = 'lib\monocypher\src\monocypher.h'; dst = 'monocypher.h' }
)
foreach ($f in $files) {
    $s = Join-Path $fw $f.src
    $d = Join-Path $dst $f.dst
    New-Item -ItemType Directory -Force (Split-Path $d -Parent) | Out-Null
    Copy-Item $s $d -Force
}
# Flat copies: rewrite quoted includes to flat names (arduino-cli only compiles sketch-root sources).
(Get-Content (Join-Path $dst 'CommandProtocol.cpp') -Raw) -replace '#include "transport/CommandProtocol\.h"', '#include "CommandProtocol.h"' | Set-Content (Join-Path $dst 'CommandProtocol.cpp') -NoNewline
(Get-Content (Join-Path $dst 'CommandProtocol.h') -Raw) -replace '#include "calibration/Calibration\.h"', '#include "Calibration.h"' | Set-Content (Join-Path $dst 'CommandProtocol.h') -NoNewline
(Get-Content (Join-Path $dst 'Calibration.cpp') -Raw) -replace '#include "calibration/Calibration\.h"', '#include "Calibration.h"' | Set-Content (Join-Path $dst 'Calibration.cpp') -NoNewline
# Wio copies carry their own firmware version string; the Nano originals keep 0.4.0.
$cp = Join-Path $dst 'CommandProtocol.cpp'
(Get-Content $cp -Raw) -replace 'FIRMWARE_VERSION\[\] = "0\.4\.0"', 'FIRMWARE_VERSION[] = "0.1.0"' |
    Set-Content $cp -NoNewline
Write-Host "shared core synced from $fw"
