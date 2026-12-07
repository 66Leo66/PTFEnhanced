<#
.SYNOPSIS
  The MSVC toolset's redistributable CRT for one architecture, shared by every Windows packer.

.DESCRIPTION
  Everything here links the DYNAMIC CRT (/MD): the Rust exes, SDL3.dll, and Skia, whose bundled
  HarfBuzz locks a std::mutex. A msvcp140.dll older than 14.40 (VS 17.10's constexpr std::mutex)
  dereferences null on that lock, and the process dies with 0xC0000005 in MSVCP140.dll. Shipping
  the toolset's own DLLs beside the exe wins the loader search over System32 on every machine.
#>

# The toolset's redistributable CRT for one arch (...\VC\Redist\MSVC\<ver>\<arch>\Microsoft.VC143.CRT).
# VCToolsRedistDir is what vcvars exports; without it, ask vswhere for every VS/Build Tools install
# and take the newest redist found. The DLLs must be at least as new as the STL that built Skia.
function Find-VcRedistCrt([string]$Arch) {
    $roots = @()
    if ($env:VCToolsRedistDir) { $roots += $env:VCToolsRedistDir }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path $vswhere) {
        $roots += & $vswhere -products * -prerelease -property installationPath |
            ForEach-Object { Join-Path $_ 'VC\Redist\MSVC' }
    }
    $hit = $roots | Where-Object { Test-Path $_ } |
        ForEach-Object { Get-ChildItem -Path $_ -Recurse -Directory -Filter 'Microsoft.VC143.CRT' -ErrorAction SilentlyContinue } |
        Where-Object { $_.FullName -match "\\$Arch\\Microsoft\.VC143\.CRT$" } |
        # Newest version wins; at equal version the desktop set beats onecore\<arch> (Build Tools
        # ships arm64 only under onecore, so that one stays as the fallback).
        Sort-Object { [version]([regex]::Match($_.FullName, '\\(\d+\.\d+\.\d+)\\').Groups[1].Value) }, { $_.FullName -notmatch '\\onecore\\' } |
        Select-Object -Last 1
    if (-not $hit) { throw "Microsoft.VC143.CRT for $Arch not found under $($roots -join '; ') - install the MSVC v143 toolset." }
    $hit.FullName
}

# The runtime DLLs copied beside the exe: msvcp140* and vcruntime140*, the forwarder included.
function Get-VcRedistDlls([string]$Arch) {
    $crt = Find-VcRedistCrt $Arch
    $dlls = Get-ChildItem -Path $crt -File |
        Where-Object { $_.Name -match '^(msvcp140|vcruntime140)[^\\]*\.dll$' }
    if ($dlls.Count -lt 3) { throw "expected msvcp140*.dll + vcruntime140*.dll in $crt, found $($dlls.Count)" }
    $dlls
}
