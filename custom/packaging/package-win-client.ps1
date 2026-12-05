# Package portable Windows Client (.zip) — ZERO WinUI 3, ZERO MSIX, ZERO WebView2.
param(
    [string]$Version = "0.48.0-custom",
    [switch]$WithEasyTier
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path "$PSScriptRoot\..\.."
$Features = if ($WithEasyTier) { "--features easytier-embed" } else { "" }

Push-Location $RepoRoot
try {
    Write-Host "Building portable ptfenhanced-client.exe..."
    if ($WithEasyTier) {
        cargo build --release -p pf-custom-client-win --features easytier-embed
    } else {
        cargo build --release -p pf-custom-client-win
    }

    $StageDir = Join-Path $RepoRoot "dist\ptfenhanced-win-portable-$Version"
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    New-Item -ItemType Directory -Path $StageDir | Out-Null

    Copy-Item (Join-Path $RepoRoot "target\release\ptfenhanced-client.exe") $StageDir
    # Marker enables portable config/identity storage beside the executable.
    New-Item -ItemType File -Path (Join-Path $StageDir "portable.marker") | Out-Null

    $ZipPath = Join-Path $RepoRoot "dist\ptfenhanced-win-portable-$Version-x64.zip"
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath
    Write-Host "Packaged portable client: $ZipPath"
} finally {
    Pop-Location
}
