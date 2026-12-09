# Makes what people download for Windows from the release build:
#   target\release\pAutofill-<version>-windows-x64-setup.exe   (with Inno Setup 6 installed)
#   target\release\pAutofill-<version>-windows-x64.zip         (the program on its own)
#   desktop\packaging\windows\package.ps1   (after cargo build --locked --release -p pautofill-desktop)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..\..')
$binary = Join-Path $root 'target\release\pautofill.exe'
if (-not (Test-Path $binary)) {
    throw 'Build first: cargo build --locked --release -p pautofill-desktop'
}
$manifest = Get-Content (Join-Path $root 'desktop\app\Cargo.toml') -Raw
if ($manifest -notmatch '(?m)^version = "([^"]+)"') { throw 'No version in desktop/app/Cargo.toml' }
$version = $Matches[1]
$out = Join-Path $root 'target\release'

# The installer's own icon: the PNG wrapped as an icon file, as build.rs does for the program.
$png = [IO.File]::ReadAllBytes((Join-Path $root 'desktop\app\assets\icon.png'))
$side = { param($at) $n = ([int]$png[$at] -shl 24) -bor ([int]$png[$at + 1] -shl 16) -bor ([int]$png[$at + 2] -shl 8) -bor $png[$at + 3]; if ($n -ge 256) { 0 } else { $n } }
$icon = New-Object IO.MemoryStream
$w = New-Object IO.BinaryWriter $icon
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]1)
$w.Write([byte](& $side 16)); $w.Write([byte](& $side 20)); $w.Write([byte]0); $w.Write([byte]0)
$w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$png.Length); $w.Write([uint32]22)
$w.Write($png)
[IO.File]::WriteAllBytes((Join-Path $out 'pautofill.ico'), $icon.ToArray())

$zip = Join-Path $out "pAutofill-$version-windows-x64.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $binary -DestinationPath $zip
$zip
(Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()

$iscc = @(
    (Get-Command iscc -ErrorAction SilentlyContinue).Source,
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) {
    Write-Warning 'Inno Setup 6 is not installed, so only the zip was made. Install it with: winget install JRSoftware.InnoSetup'
    return
}
& $iscc /Q "/DVersion=$version" "/DBinary=$binary" (Join-Path $PSScriptRoot 'pautofill.iss')
if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed ($LASTEXITCODE)" }
$setup = Join-Path $out "pAutofill-$version-windows-x64-setup.exe"
$setup
(Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
