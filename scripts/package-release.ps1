<#
.SYNOPSIS
    Packages Float Lyric (float-lyric.exe + youtube-extension/ + quick tester guide)
    into dist/FloatLyric-v<version>-win64.zip compatible with the built-in 1-click Self-Updater.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/package-release.ps1
    powershell -ExecutionPolicy Bypass -File scripts/package-release.ps1 -SkipBuild
#>
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$CargoToml = Join-Path $RepoRoot "native\Cargo.toml"

# Read version from native/Cargo.toml
$verMatch = Select-String -Path $CargoToml -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $verMatch) {
    throw "Could not read version from $CargoToml"
}
$Version = $verMatch.Matches[0].Groups[1].Value
Write-Host "==> Packaging Float Lyric v$Version" -ForegroundColor Cyan

$ExePath = Join-Path $RepoRoot "native\target\release\float-lyric.exe"
if (-not $SkipBuild) {
    $vcvars = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
    if (Test-Path $vcvars) {
        Write-Host "==> Building release binary with MSVC..." -ForegroundColor Cyan
        cmd /c "call `"$vcvars`" >nul && cargo build --release --manifest-path `"$CargoToml`""
    } else {
        Write-Host "==> Building release binary..." -ForegroundColor Cyan
        cargo build --release --manifest-path "$CargoToml"
    }
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }
}

if (-not (Test-Path $ExePath)) {
    throw "Release binary not found at $ExePath. Run without -SkipBuild first."
}

$DistDir = Join-Path $RepoRoot "dist"
$StageDir = Join-Path $DistDir "stage_v$Version"
$ZipPath = Join-Path $DistDir "FloatLyric-v$Version-win64.zip"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

# 1. Copy float-lyric.exe
Copy-Item -Path $ExePath -Destination (Join-Path $StageDir "float-lyric.exe")

# 2. Copy youtube-extension/
$ExtSrc = Join-Path $RepoRoot "youtube-extension"
$ExtDst = Join-Path $StageDir "youtube-extension"
Copy-Item -Recurse -Path $ExtSrc -Destination $ExtDst

# 3. Create concise Vietnamese tester setup guide
$Guide = @"
============================================================
  FLOAT LYRIC v$Version - HUONG DAN CAI DAT & CAP NHAT
============================================================

1. CAI DAT LAN DAU (chi lam 1 lan):
   - Giai nen TOAN BO goi nay vao 1 thu muc co dinh
     (VD: D:\FloatLyric\ — KHONG giai nen vao C:\Program Files).
   - Chay file "float-lyric.exe".
     * Neu Windows hien man hinh xanh (SmartScreen):
       chon "More info" -> "Run anyway".
   - Cai Extension Chrome / Edge (de dong bo YouTube CC & chinh App):
     1) Mo chrome://extensions (hoac edge://extensions)
     2) Bat "Developer mode" (Che do nha phat trien) o goc tren phai
     3) Bam "Load unpacked" -> chon thu muc "youtube-extension" trong thu muc nay.

2. CAP NHAT KHI CO BAN MOI (1-CLICK):
   - Moi khi co ban moi tren GitHub, App se tu bao tren Popup Extension.
   - Bam nut "Cap nhat 1-click" -> App tu tai, cap nhat ca file .exe
     lan thu muc youtube-extension va tu khoi dong lai!
   - Sau khi App mo lai, bam them nut "Nap lai Extension" ngay tren Popup
     la xong (khong can vao chrome://extensions, khong mat cai dat!).

3. GUI GOP Y / BAO BAI SAI LOI HOAC LECH GIO:
   - Mo Popup Extension -> tab "Chinh App" -> cuon xuong muc "Cap nhat & Gop y"
     -> bam nut "Copy bao loi / Gop y" roi dan (Ctrl+V) gui cho tac gia!

Phim tat nhanh:
  Ctrl + Alt + L : Khoa xuyen chuot & an khung / Mo khoa keo vi tri
  Ctrl + Alt + H : An / Hien khung loi nhac
  Ctrl + Alt + [ / ] : Lui / Som loi +/-0.10s
  Ctrl + Alt + T : Tap-to-Sync (Neo cau dau / Remix)
"@
[System.IO.File]::WriteAllText((Join-Path $StageDir "HUONG-DAN-CAI-DAT.txt"), $Guide, [System.Text.UTF8Encoding]::new($false))

# 4. Pack into standard ZIP (Deflate + CRC-32, forward slashes)
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($StageDir, $ZipPath, [System.IO.Compression.CompressionLevel]::Optimal, $false)

Remove-Item -Recurse -Force $StageDir

$SizeMb = [Math]::Round((Get-Item $ZipPath).Length / 1MB, 2)
Write-Host "==> Created $ZipPath ($SizeMb MB)" -ForegroundColor Green
Write-Host "    Upload this zip to GitHub Releases (tag v$Version) for 1-click auto-update!" -ForegroundColor Yellow
