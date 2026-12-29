param(
    [string]$Version = "v1.0.0",
    [string]$LiteDir = "target\x86_64-pc-windows-msvc\release",
    [string]$SelfContainedDir = "target-sc\x86_64-pc-windows-msvc\release",
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Helper: write UTF-8 with BOM + CRLF so Windows Notepad displays Japanese cleanly
function Copy-AsNotepadTxt([string]$Src, [string]$Dst) {
    $text = Get-Content -Path $Src -Raw -Encoding utf8
    $crlf = ($text -replace "`r?`n", "`r`n")
    $utf8Bom = New-Object System.Text.UTF8Encoding($true)
    [System.IO.File]::WriteAllText((Join-Path (Get-Location) $Dst), $crlf, $utf8Bom)
}

# 1. Package Self-Contained Distribution (clean top-level launcher + app\ runtime dir)
$scName = "jp-game-patcher-$Version-windows-x64"
$scStage = Join-Path $OutDir $scName
$scAppDir = Join-Path $scStage "app"
if (Test-Path $scStage) { Remove-Item -Recurse -Force $scStage }
New-Item -ItemType Directory -Force -Path $scAppDir | Out-Null

# Top-level thin launcher named cleanly for end users
Copy-Item (Join-Path $LiteDir "jp-game-patcher-launcher.exe") -Destination (Join-Path $scStage "JP Game Patcher.exe") -Force

# Place ONLY explicitly allowed self-contained executable + Windows App Runtime files inside app\
$scCoreExe = Join-Path $SelfContainedDir "jp-game-patcher.exe"
if (-not (Test-Path $scCoreExe)) {
    throw "Self-contained core executable not found: $scCoreExe"
}
Copy-Item -Path $scCoreExe -Destination $scAppDir -Force

Get-ChildItem -Path $SelfContainedDir -File | Where-Object {
    $_.Extension -in @(".dll", ".pri")
} | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination $scAppDir -Force
}

Get-ChildItem -Path $SelfContainedDir -Directory | Where-Object {
    $_.Name -eq "Microsoft.UI.Xaml" -or $_.Name -match '^[a-z]{2,3}(-[A-Za-z0-9]+)+$'
} | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination $scAppDir -Recurse -Force
}

Copy-AsNotepadTxt "docs\使い方.txt" (Join-Path $scStage "使い方.txt")
Copy-AsNotepadTxt "LICENSE" (Join-Path $scStage "LICENSE.txt")

$scZip = Join-Path $OutDir "$scName.zip"
if (Test-Path $scZip) { Remove-Item -Force $scZip }
Compress-Archive -Path "$scStage\*" -DestinationPath $scZip -CompressionLevel Optimal

# 2. Package Lightweight Standalone Distribution (for PCs with Windows App Runtime 2.6.4+ 2.x installed)
$liteName = "jp-game-patcher-$Version-windows-x64-lite"
$liteStage = Join-Path $OutDir $liteName
if (Test-Path $liteStage) { Remove-Item -Recurse -Force $liteStage }
New-Item -ItemType Directory -Force -Path $liteStage | Out-Null

Copy-Item (Join-Path $LiteDir "jp-game-patcher.exe") -Destination (Join-Path $liteStage "JP Game Patcher.exe") -Force
Copy-AsNotepadTxt "docs\使い方.txt" (Join-Path $liteStage "使い方.txt")
Copy-AsNotepadTxt "LICENSE" (Join-Path $liteStage "LICENSE.txt")

$liteZip = Join-Path $OutDir "$liteName.zip"
if (Test-Path $liteZip) { Remove-Item -Force $liteZip }
Compress-Archive -Path "$liteStage\*" -DestinationPath $liteZip -CompressionLevel Optimal

# 3. Generate SHA256SUMS.txt
$hashes = @(
    ("{0}  {1}" -f (Get-FileHash $scZip -Algorithm SHA256).Hash.ToLower(), (Split-Path $scZip -Leaf))
    ("{0}  {1}" -f (Get-FileHash $liteZip -Algorithm SHA256).Hash.ToLower(), (Split-Path $liteZip -Leaf))
    ("{0}  JP Game Patcher.exe (self-contained launcher)" -f (Get-FileHash (Join-Path $scStage "JP Game Patcher.exe") -Algorithm SHA256).Hash.ToLower())
    ("{0}  app/jp-game-patcher.exe (self-contained core)" -f (Get-FileHash (Join-Path $scAppDir "jp-game-patcher.exe") -Algorithm SHA256).Hash.ToLower())
    ("{0}  JP Game Patcher.exe (lite)" -f (Get-FileHash (Join-Path $liteStage "JP Game Patcher.exe") -Algorithm SHA256).Hash.ToLower())
)
$sumFile = Join-Path $OutDir "SHA256SUMS.txt"
$hashes | Set-Content -Path $sumFile -Encoding ascii

Write-Output "=== TOP-LEVEL SELF-CONTAINED FOLDER ==="
Get-ChildItem $scStage | Select-Object Name, Mode, Length
Write-Output "=== TOP-LEVEL LITE FOLDER ==="
Get-ChildItem $liteStage | Select-Object Name, Mode, Length
Write-Output "=== PACKAGED ARCHIVES ==="
Get-Item $scZip, $liteZip, $sumFile | Select-Object Name, Length, LastWriteTime
Write-Output "=== SHA256SUMS ==="
Get-Content $sumFile
