param(
    [string]$InstallDir = "D:\APP\altwall"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot

try {
    Write-Host "Building altwall & uninstall (release)..." -ForegroundColor Cyan
    cargo build --release --bins
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE" }

    Get-Process -Name "altwall" -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 300

    New-Item -ItemType Directory -Force -Path $InstallDir, "$InstallDir\config", "$InstallDir\cache\media", "$InstallDir\cache\thumbnails", "$InstallDir\cache\webview2", "$InstallDir\backups" | Out-Null

    Copy-Item "$RepoRoot\target\release\altwall.exe" "$InstallDir\altwall.exe" -Force
    Copy-Item "$RepoRoot\target\release\uninstall.exe" "$InstallDir\uninstall.exe" -Force

    Write-Host "Installed successfully to $InstallDir" -ForegroundColor Green
} finally {
    Pop-Location
}
