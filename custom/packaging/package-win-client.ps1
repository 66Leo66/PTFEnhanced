# Package portable Windows Client (.zip) — ZERO WinUI 3, ZERO MSIX, ZERO WebView2.
param(
    [string]$Version = "0.48.0-custom",
    [switch]$WithEasyTier
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path "$PSScriptRoot\..\.."

# SDL3.dll sits beside the exe after a clean build, because sdl3-sys' build script installs it
# into the cargo target root. A CI cache keeps that root's directories but drops its files, so a
# restored sdl3-sys leaves the DLL only under build/sdl3-sys-*/out/bin/ and cargo never restages
# it. Both paths are the same build's output; take whichever exists.
function Find-Sdl3Dll([string]$TargetDir) {
    $direct = Join-Path $TargetDir 'SDL3.dll'
    if (Test-Path $direct) { return $direct }
    $staged = Get-ChildItem -Path (Join-Path $TargetDir 'build') -Directory -Filter 'sdl3-sys-*' -ErrorAction SilentlyContinue |
        ForEach-Object { Join-Path $_.FullName 'out\bin\SDL3.dll' } |
        Where-Object { Test-Path $_ } |
        Get-Item |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1 -ExpandProperty FullName
    if (-not $staged) { throw "SDL3.dll not found in $TargetDir or its sdl3-sys build output" }
    $staged
}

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

    # The exe alone is not the client: SDL3.dll is built from source and the CRT must ride along
    # for a machine without the VC++ redistributable. Either omission fails at launch with a
    # loader dialog, so every required file is checked instead of copied blindly.
    . (Join-Path $RepoRoot "clients\windows\packaging\vcrt.ps1")
    $exe = Join-Path $TargetDir 'ptfenhanced-client.exe'
    if (-not (Test-Path $exe)) { throw "missing build artifact 'ptfenhanced-client.exe' in $TargetDir" }
    Copy-Item $exe $StageDir -Force
    Copy-Item (Find-Sdl3Dll $TargetDir) $StageDir -Force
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
