# Builds Dock Lens and packs it with PixelPerch and the installer: as an
# archive, and as the one file PixelPerch-WinTab-Setup.exe beside it. Build
# PixelPerch first (cargo build --release).
#
#   powershell -ExecutionPolicy Bypass -File DockLens\installer\make-zip.ps1
param([string]$Out)
$ErrorActionPreference = 'Stop'
$lens = Split-Path $PSScriptRoot
$root = Split-Path $lens
if (!$Out) { $Out = Join-Path $root 'dist\PixelPerch-WinTab.zip' }
$app = Join-Path $root 'target\release\pixelperch.exe'
if (!(Test-Path -LiteralPath $app)) { throw 'Build PixelPerch first: cargo build --release' }
Push-Location -LiteralPath $lens
try {
    $ErrorActionPreference = 'Continue'
    cmd /c ".\build.cmd" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Dock Lens did not build' }
    $ErrorActionPreference = 'Stop'
} finally { Pop-Location }

$box = Join-Path $root 'dist\PixelPerch-WinTab'
if (Test-Path -LiteralPath $box) { Remove-Item -LiteralPath $box -Recurse -Force }
$files = Join-Path $box 'files'
$null = New-Item -ItemType Directory -Force $files
Copy-Item -LiteralPath $app -Destination (Join-Path $files 'PixelPerch-Setup.exe')
Copy-Item -LiteralPath (Join-Path $lens 'PixelPerchDockLens.exe') -Destination $files
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'DockLens.ps1') -Destination $files
foreach ($f in 'Install.cmd', 'Uninstall.cmd') { Copy-Item -LiteralPath (Join-Path $PSScriptRoot $f) -Destination $box }
Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $box 'LICENSE.txt')
$bom = New-Object Text.UTF8Encoding $true
[IO.File]::WriteAllText((Join-Path $box 'README.txt'), [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'README.txt')), $bom)

$text = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'Install.ps1'))
foreach ($p in @(@('@SETUP@', 'PixelPerch-Setup.exe'), @('@LENS@', 'PixelPerchDockLens.exe'), @('@SCRIPT@', 'DockLens.ps1'))) {
    if ($text.IndexOf($p[0]) -lt 0) { throw "No place for $($p[0])" }
    $text = $text.Replace($p[0], (Get-FileHash -LiteralPath (Join-Path $files $p[1]) -Algorithm SHA256).Hash)
}
[IO.File]::WriteAllText((Join-Path $files 'Install.ps1'), $text, $bom)

if (Test-Path -LiteralPath $Out) { Remove-Item -LiteralPath $Out -Force }
Compress-Archive -LiteralPath $box -DestinationPath $Out
$hash = (Get-FileHash -LiteralPath $Out -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$Out.sha256", "$hash  $(Split-Path $Out -Leaf)`n")
$ErrorActionPreference = 'Continue'
cmd /c "`"$(Join-Path $PSScriptRoot 'setup.cmd')`"" | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'The setup file did not build' }
$ErrorActionPreference = 'Stop'
$one = Join-Path $root 'dist\PixelPerch-WinTab-Setup.exe'
$sum = (Get-FileHash -LiteralPath $one -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$one.sha256", "$sum  $(Split-Path $one -Leaf)`n")
"$one`n$((Get-Item -LiteralPath $one).Length) bytes`n$sum"
"$Out`n$((Get-Item -LiteralPath $Out).Length) bytes`n$hash"
