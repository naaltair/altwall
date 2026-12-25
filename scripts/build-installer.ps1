param(
    [string]$OutDir = "dist"
)
$ErrorActionPreference = "Stop"

$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if ((Test-Path $cargoBin) -and -not ($env:PATH -split ';' | Where-Object { $_ -eq $cargoBin })) {
    $env:PATH = "$cargoBin;$env:PATH"
}

$repo = Split-Path -Parent $PSScriptRoot
Push-Location $repo
try {
    Write-Host "[1/4] Building native Win11 Taskbar TAP DLL (altwall_tap.dll)..." -ForegroundColor Cyan
    Push-Location (Join-Path $repo "tap")
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "altwall_tap build failed" }
    } finally {
        Pop-Location
    }

    Write-Host "[2/4] Building release binaries (altwall + uninstall)..." -ForegroundColor Cyan
    cargo build --release --bin altwall --bin uninstall
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed" }

    Write-Host "[3/4] Compressing embedded installer payloads..." -ForegroundColor Cyan
    $payloadDir = Join-Path $repo "target\payload"
    New-Item -ItemType Directory -Force -Path $payloadDir | Out-Null

    function Compress-Deflate([string]$Src, [string]$Dst) {
        $inBytes = [System.IO.File]::ReadAllBytes($Src)
        $ms = New-Object System.IO.MemoryStream
        $ds = New-Object System.IO.Compression.DeflateStream($ms, [System.IO.Compression.CompressionLevel]::Optimal, $true)
        $ds.Write($inBytes, 0, $inBytes.Length)
        $ds.Close()
        [System.IO.File]::WriteAllBytes($Dst, $ms.ToArray())
        $ms.Close()
    }

    Compress-Deflate (Join-Path $repo "target\release\altwall.exe") (Join-Path $payloadDir "altwall.deflate")
    Compress-Deflate (Join-Path $repo "target\release\uninstall.exe") (Join-Path $payloadDir "uninstall.deflate")
    Compress-Deflate (Join-Path $repo "tap\target\release\altwall_tap.dll") (Join-Path $payloadDir "altwall_tap.deflate")

    Write-Host "[4/4] Building standalone installer (altwall-v1.0-setup.exe)..." -ForegroundColor Cyan
    cargo build --release --bin altwall-setup --features installer
    if ($LASTEXITCODE -ne 0) { throw "Installer build failed" }

    $outPath = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repo $OutDir }
    New-Item -ItemType Directory -Force -Path $outPath | Out-Null
    $finalExe = Join-Path $outPath "altwall-v1.0-setup.exe"
    Copy-Item -LiteralPath (Join-Path $repo "target\release\altwall-setup.exe") -Destination $finalExe -Force

    $sizeKB = [Math]::Round((Get-Item $finalExe).Length / 1KB, 1)
    Write-Host "Done! Installer built at: $finalExe ($sizeKB KB)" -ForegroundColor Green
} finally {
    Pop-Location
}
