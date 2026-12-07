# Package portable Windows Client (.zip) — ZERO WinUI 3, ZERO MSIX, ZERO WebView2.
param(
    [string]$Version = "0.48.0-custom",
    [switch]$WithEasyTier
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path "$PSScriptRoot\..\.."

Push-Location $RepoRoot
try {
    Write-Host "Building portable ptfenhanced-client.exe..."
    if ($WithEasyTier) {
        cargo build --release -p pf-custom-client-win --features easytier-embed
    } else {
        cargo build --release -p pf-custom-client-win
    }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }

    $TargetDir = Join-Path $RepoRoot "target\release"
    $StageDir = Join-Path $RepoRoot "dist\ptfenhanced-win-portable-$Version"
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    New-Item -ItemType Directory -Path $StageDir | Out-Null

    # The exe alone is not the client: SDL3.dll is built from source and staged beside it, and the
    # CRT must ride along for a machine without the VC++ redistributable. Either omission fails at
    # launch with a loader dialog, so every required file is checked instead of copied blindly.
    . (Join-Path $RepoRoot "clients\windows\packaging\vcrt.ps1")
    $required = @('ptfenhanced-client.exe', 'SDL3.dll')
    $missing = $required | Where-Object { -not (Test-Path (Join-Path $TargetDir $_)) }
    if ($missing) { throw "missing runtime file(s) in ${TargetDir}: $($missing -join ', ')" }
    foreach ($f in $required) { Copy-Item (Join-Path $TargetDir $f) $StageDir -Force }
    foreach ($d in Get-VcRedistDlls 'x64') { Copy-Item $d.FullName $StageDir -Force }

    # Marker enables portable config/identity storage beside the executable.
    New-Item -ItemType File -Path (Join-Path $StageDir "portable.marker") | Out-Null

    $ZipPath = Join-Path $RepoRoot "dist\ptfenhanced-win-portable-$Version-x64.zip"
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath
    Write-Host "Packaged portable client: $ZipPath"
} finally {
    Pop-Location
}
