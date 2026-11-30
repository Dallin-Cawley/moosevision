# Install moosevision on Windows. Same steps and result as install.sh on Linux.
#   powershell -ExecutionPolicy Bypass -File install.ps1                  # GPU via DirectML (any GPU), else CPU
#   powershell -ExecutionPolicy Bypass -File install.ps1 -Runtime cpu     # or force one: directml | cuda | cpu
#   powershell -ExecutionPolicy Bypass -File install.ps1 -Export          # also install PyTorch tools to re-create the .onnx models
param([ValidateSet("auto", "directml", "cuda", "cpu")][string]$Runtime = "auto", [switch]$Export)
$ErrorActionPreference = "Stop"
function Check($what) { if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)" } }

function Find-Python {
    # Skip the Microsoft Store stub (...\WindowsApps\python.exe), which only prints "Python was not found".
    $candidates = @()
    foreach ($launcher in @("$env:LOCALAPPDATA\Programs\Python\Launcher\py.exe", "$env:WINDIR\py.exe")) {
        if (Test-Path $launcher) {
            foreach ($v in "3.14", "3.13", "3.12", "3.11") {
                $exe = & $launcher "-$v" -c "import sys; print(sys.executable)" 2>$null
                if ($LASTEXITCODE -eq 0 -and $exe) { $candidates += $exe.Trim(); break }
            }
        }
    }
    foreach ($v in "314", "313", "312", "311") {
        $candidates += "$env:LOCALAPPDATA\Programs\Python\Python$v\python.exe", "$env:ProgramFiles\Python$v\python.exe"
    }
    foreach ($p in $candidates) { if ($p -and (Test-Path $p)) { return $p } }
    throw "Python 3.11+ not found. Install it (winget install Python.Python.3.14), open a new PowerShell window, and run this again."
}

$Repo = $PSScriptRoot
# A venv inside a WSL folder (\\wsl.localhost\...) would be slow and clash with Linux's .venv.
$Venv = if ($Repo.StartsWith("\\")) { Join-Path $env:USERPROFILE "moosevision-venv" } else { Join-Path $Repo ".venv" }
$VPy = Join-Path $Venv "Scripts\python.exe"
if (-not (Test-Path $VPy)) {
    $Python = Find-Python
    Write-Host "Using $Python"
    & $Python -m venv $Venv; Check "Creating the virtual environment"
}

if ($Runtime -eq "auto") { $Runtime = "directml" }  # DirectML works with any DirectX 12 GPU; falls back to CPU
Write-Host "engine: $Runtime"
$want = @{ cpu = "onnxruntime"; cuda = "onnxruntime-gpu"; directml = "onnxruntime-directml" }[$Runtime]
$ErrorActionPreference = "Continue"  # PowerShell 5.1 treats pip's "not installed" warning as an error
foreach ($other in "onnxruntime", "onnxruntime-gpu", "onnxruntime-directml") {  # only one flavour at a time
    if ($other -ne $want) { & $VPy -m pip uninstall -y -q $other *> $null }
}
$ErrorActionPreference = "Stop"

& $VPy -m pip install -q --upgrade pip; Check "Upgrading pip"
$extras = $Runtime; if ($Export) { $extras += ",export" }
& $VPy -m pip install -q -e "$Repo[$extras]"; Check "Installing moosevision"
if ($Export) {
    & $VPy -m pip install -q --no-deps ultralytics-yolov5; Check "Installing yolov5"
    & $VPy -m pip install -q megadetector; Check "Installing megadetector"
}

# Launcher, so it runs the same way as on Linux:  .\moosevision sort <photos> -o <output>
Set-Content -Encoding ASCII -Path (Join-Path $Repo "moosevision.cmd") -Value "@echo off`r`n`"$Venv\Scripts\moosevision.exe`" %*"

Write-Host ""
& (Join-Path $Venv "Scripts\moosevision.exe") doctor --no-benchmark
Write-Host ""
Write-Host "Done. Run:  .\moosevision sort <photos folder> -o <output folder>"
