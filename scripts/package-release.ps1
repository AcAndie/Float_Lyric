<#
.SYNOPSIS
    Packages Float Lyric (float-lyric.exe + youtube-extension/ + quick tester guide)
    into dist/FloatLyric-v<version>-win64.zip along with SHA256SUMS.txt.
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
$StageDir = Join-Path $DistDir ("stage_v$Version-" + [Guid]::NewGuid().ToString('N'))
$ZipPath = Join-Path $DistDir "FloatLyric-v$Version-win64.zip"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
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
     * Ban nay chua co chu ky so thuong mai. Neu SmartScreen canh bao,
       chi tiep tuc khi tin cay nguon gui va SHA256 khop file SHA256SUMS.txt.
   - Cai Extension Chrome / Edge (de dong bo YouTube CC & chinh App):
     1) Mo chrome://extensions (hoac edge://extensions)
     2) Bat "Developer mode" (Che do nha phat trien) o goc tren phai
     3) Bam "Load unpacked" -> chon thu muc "youtube-extension" trong thu muc nay.

2. CAP NHAT KHI CO BAN MOI:
   - Moi khi co ban moi tren GitHub, App se thong bao tren Popup Extension va Tray Menu.
   - Bam nut "Mo trang tai (GitHub)" de mo trang Releases, tai file ZIP moi va giai nen de len thu muc cu.
   - Neu Extension co thay doi, bam nut Reload trong chrome://extensions.

3. GUI GOP Y / BAO BAI SAI LOI HOAC LECH GIO:
   - Khi thay van de, mo Popup Extension -> bam "Ghi nhan gop y" NGAY tai doan do.
     He thong chup link va moc video, nguon loi, offset/rate, trang thai DSP/CC neu khop.
   - Chon loai phan hoi, ghi nhan xet (loi som/cham bao nhieu, dieu mong doi,
     lan nghe dau hay nghe lai), bam "Luu nhan xet" hoac "Luu & copy bao cao".
   - De bao nhieu bai: mo "Da luu" trong popup -> "Copy tat ca".
   - Chi luu tren trinh duyet, khong tu dong gui. Kiem tra noi dung truoc khi dan gui.
   - Neu khong lay duoc moc video/app, bao cao se ghi ro (khong doan tu URL).
   - Sau khi cap nhat extension, Reload extension va tai lai tab YouTube cu neu can.

Phim tat nhanh:
  Ctrl + Alt + L : Khoa xuyen chuot & an khung / Mo khoa keo vi tri
  Ctrl + Alt + H : An / Hien khung loi nhac
  Ctrl + Alt + [ / ] : Lui / Som loi +/-0.10s
  Ctrl + Alt + T : Tap-to-Sync (Neo cau dau / Remix)
"@
[System.IO.File]::WriteAllText((Join-Path $StageDir "HUONG-DAN-CAI-DAT.txt"), $Guide, [System.Text.UTF8Encoding]::new($false))

# 4. Pack into standard ZIP (Deflate + CRC-32, guaranteed POSIX forward slashes even on PS 5.1)
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipStream = [System.IO.File]::Open($ZipPath, [System.IO.FileMode]::Create)
try {
    $archive = New-Object System.IO.Compression.ZipArchive($zipStream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        $stageFull = (Resolve-Path $StageDir).Path.TrimEnd('\', '/')
        Get-ChildItem -Path $StageDir -Recurse -File | ForEach-Object {
            $rel = $_.FullName.Substring($stageFull.Length + 1).Replace('\', '/')
            $entry = $archive.CreateEntry($rel, [System.IO.Compression.CompressionLevel]::Optimal)
            $inStream = [System.IO.File]::OpenRead($_.FullName)
            try {
                $outStream = $entry.Open()
                try { $inStream.CopyTo($outStream) } finally { $outStream.Dispose() }
            } finally {
                $inStream.Dispose()
            }
        }
    } finally {
        $archive.Dispose()
    }
} finally {
    $zipStream.Dispose()
}

# Only clean this run's unique staging directory after verifying its final target.
$resolvedStage = (Resolve-Path -LiteralPath $StageDir).Path
$resolvedDist = (Resolve-Path -LiteralPath $DistDir).Path.TrimEnd('\', '/')
if (-not $resolvedStage.StartsWith($resolvedDist + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase) -or
    (Split-Path -Parent $resolvedStage) -ne $resolvedDist) {
    throw "Unexpected staging directory: $resolvedStage"
}
Remove-Item -LiteralPath $resolvedStage -Recurse -Force

# 5. Generate SHA256SUMS.txt for manual download verification
$ShaPath = Join-Path $DistDir "SHA256SUMS.txt"
$zipHash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$exeHash = (Get-FileHash -Path $ExePath -Algorithm SHA256).Hash.ToLowerInvariant()
$shaContent = "$zipHash  FloatLyric-v$Version-win64.zip`n$exeHash  float-lyric.exe`n"
[System.IO.File]::WriteAllText($ShaPath, $shaContent, [System.Text.UTF8Encoding]::new($false))

# Developer/local tester convenience: keep source tree and build output intact,
# but make the same release executable directly accessible at repository root.
$RootExe = Join-Path $RepoRoot "float-lyric.exe"
Copy-Item -LiteralPath $ExePath -Destination $RootExe -Force
if ((Get-FileHash -LiteralPath $RootExe -Algorithm SHA256).Hash.ToLowerInvariant() -ne $exeHash) {
    throw "Root executable differs from packaged binary"
}

$SizeMb = [Math]::Round((Get-Item $ZipPath).Length / 1MB, 2)
Write-Host "==> Created $ZipPath ($SizeMb MB) + $ShaPath" -ForegroundColor Green
Write-Host "==> Local launcher: $RootExe" -ForegroundColor Green
Write-Host "    Upload zip, exe & SHA256SUMS.txt to GitHub Releases (tag v$Version)!" -ForegroundColor Yellow
