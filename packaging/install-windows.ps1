# Resona Windows Installer
# Downloads the latest release from GitHub, verifies SHA-256, installs to %LOCALAPPDATA%\Resona,
# registers Start Menu + Desktop shortcuts and Apps & Features entry, then launches Resona.

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = "Grinnazar/yt-music-fast"
$Asset = "resona-windows-x86_64.exe"
$BaseUrl = "https://github.com/$Repo/releases/latest/download"
$InstallDir = Join-Path $env:LOCALAPPDATA "Resona"
$TargetExe = Join-Path $InstallDir "resona.exe"

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("resona-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

try {
    $TempExe = Join-Path $TempDir $Asset
    $TempSums = Join-Path $TempDir "SHA256SUMS.txt"

    Write-Host "Downloading Resona ($Asset) from GitHub Releases..."
    Invoke-WebRequest -Uri "$BaseUrl/$Asset" -OutFile $TempExe -UseBasicParsing

    Write-Host "Downloading SHA256SUMS.txt..."
    Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS.txt" -OutFile $TempSums -UseBasicParsing

    $ExpectedHash = $null
    foreach ($line in Get-Content -Path $TempSums) {
        $trimmed = $line.Trim()
        if ([string]::IsNullOrWhiteSpace($trimmed) -or $trimmed.StartsWith("#")) { continue }
        $parts = $trimmed -split "\s+", 2
        if ($parts.Length -eq 2) {
            $name = $parts[1].Trim().TrimStart("*").TrimStart("./").TrimStart(".\")
            if ($name -ieq $Asset) {
                $ExpectedHash = $parts[0].Trim().ToLowerInvariant()
                break
            }
        }
    }

    if (-not $ExpectedHash) {
        throw "SHA256SUMS.txt does not contain an entry for $Asset."
    }

    $ActualHash = (Get-FileHash -Path $TempExe -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($ActualHash -ne $ExpectedHash) {
        throw "SHA-256 checksum mismatch for $Asset! Expected $ExpectedHash, got $ActualHash."
    }
    Write-Host "SHA-256 checksum verified."

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null

    if (Test-Path $TargetExe) {
        $OldExe = "$TargetExe.old"
        Remove-Item -LiteralPath $OldExe -Force -ErrorAction SilentlyContinue
        Move-Item -LiteralPath $TargetExe -Destination $OldExe -Force
    }

    Move-Item -LiteralPath $TempExe -Destination $TargetExe -Force

    Write-Host "Registering Resona shortcuts and Apps & Features entry..."
    & $TargetExe --install
    if ($LASTEXITCODE -ne 0) {
        throw "Resona --install exited with code $LASTEXITCODE."
    }

    Write-Host "Resona installed successfully! Launching..."
    Start-Process -FilePath $TargetExe
}
finally {
    Remove-Item -LiteralPath $TempDir -Recurse -Force -ErrorAction SilentlyContinue
}
