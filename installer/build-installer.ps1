param(
    [string]$Configuration = "release",
    [string]$QtDir = "",
    [string]$WixBin = "",
    [string]$Version = "0.1.4"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if ([string]::IsNullOrWhiteSpace($QtDir)) {
    $QtDir = Join-Path $root ".tools\Qt\6.8.3\msvc2022_64"
}
$windeploy = Join-Path $QtDir "bin\windeployqt.exe"
if (!(Test-Path $windeploy)) { throw "windeployqt not found at $windeploy. Set -QtDir or install Qt." }

Write-Host "==> Fetching Roblox API dump for the Properties panel"
$fetchToolchain = Get-Command cargo.exe -ErrorAction SilentlyContinue
if (!$fetchToolchain) { throw "cargo.exe is required to fetch the Roblox API dump." }
cargo run -p rbx-studio --bin fetch-api-dump
if ($LASTEXITCODE -ne 0) { throw "Fetching the Roblox API dump failed ($LASTEXITCODE)." }

Write-Host "==> Building Studio and standalone Player ($Configuration)"
$env:QTDIR = $QtDir
$env:PATH = "$(Join-Path $QtDir 'bin');$env:PATH"
if ($Configuration -eq "release") {
    cargo build -p rbx-studio-app -p rbx-player --release -j 2
    $buildDir = Join-Path $root "target\release"
} else {
    cargo build -p rbx-studio-app -p rbx-player -j 2
    $buildDir = Join-Path $root "target\debug"
}
$exeSrc = Join-Path $buildDir "rbx-studio-app.exe"
$playerExeSrc = Join-Path $buildDir "rustblox-player.exe"
if (!(Test-Path $exeSrc)) { throw "Built exe not found: $exeSrc" }
if (!(Test-Path $playerExeSrc)) { throw "Built Player exe not found: $playerExeSrc" }

$stage = Join-Path $root "installer\staging"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $stage "assets") | Out-Null

Write-Host "==> Staging executable and assets"
Copy-Item $exeSrc (Join-Path $stage "rbx-studio-app.exe") -Force
Copy-Item $playerExeSrc (Join-Path $stage "rustblox-player.exe") -Force
# Force the customizable Qt Quick Controls Basic style (the native Windows
# style ignores our dark-theme menu/scrollbar chrome).
Copy-Item (Join-Path $root "installer\qtquickcontrols2.conf") (Join-Path $stage "qtquickcontrols2.conf") -Force
Copy-Item (Join-Path $root "assets\*") (Join-Path $stage "assets") -Recurse -Force
# Bundle DXC: wgpu's D3D12 shader target requires shader model 5.1, which the
# legacy FXC compiler rejects. These redistributable DLLs are shipped by the SDK.
$dxcCandidates = @()
if ($env:WindowsSdkDir) {
    $sdkDir = $env:WindowsSdkDir
    $dxcCandidates += Join-Path $sdkDir "Redist\D3D\x64"
    if ($env:WindowsSDKVersion) {
        $sdkVersion = $env:WindowsSDKVersion.TrimEnd('\\')
        $dxcCandidates += Join-Path $sdkDir "bin\$sdkVersion\x64"
    }
}
$dxcCandidates += "${env:ProgramFiles(x86)}\Windows Kits\10\Redist\D3D\x64"
$dxcDir = $dxcCandidates | Where-Object {
    (Test-Path (Join-Path $_ "dxcompiler.dll")) -and (Test-Path (Join-Path $_ "dxil.dll"))
} | Select-Object -First 1
if (!$dxcDir) { throw "DXC runtime (dxcompiler.dll and dxil.dll) not found. Install the Windows SDK with D3D redistributables." }
Copy-Item (Join-Path $dxcDir "dxcompiler.dll") $stage -Force
Copy-Item (Join-Path $dxcDir "dxil.dll") $stage -Force
# Secrets/credentials are per-user and must not be bundled
if (Test-Path (Join-Path $stage "assets\..\secrets")) { }

Write-Host "==> Deploying Qt runtime"
# QML is loaded from a string at runtime (qmetaobject), so provide an import hint file for windeployqt.
$qmlHintDir = Join-Path $env:TEMP "rustblox-windeploy-qml"
New-Item -ItemType Directory -Force -Path $qmlHintDir | Out-Null
@"
import QtQuick 2.15
import QtQuick.Window 2.15
import QtQuick.Controls 2.15
import QtQuick.Dialogs 6.8
import QtQuick.Layouts 1.15
"@ | Set-Content -Encoding ASCII (Join-Path $qmlHintDir "Imports.qml")

& $windeploy --release --no-translations --compiler-runtime --qmldir $qmlHintDir --dir $stage (Join-Path $stage "rbx-studio-app.exe")
if ($LASTEXITCODE -ne 0) { throw "windeployqt failed ($LASTEXITCODE)" }

# qmetaobject apps need QtQuick/Controls/Layouts/Templates modules and their backing DLLs.
$qmlSrc = Join-Path $QtDir "qml"
if (Test-Path $qmlSrc) {
    Write-Host "==> Copying QML modules"
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "qml") | Out-Null
    foreach ($mod in @("QtQuick","QtQuick.2","QtQuick.Dialogs","QtQuick.Dialogs.quickimpl","QtQml","QtGraphicalEffects","QtQml.Models","QtQml.WorkerScript")) {
        $m = Join-Path $qmlSrc $mod
        if (Test-Path $m) { Copy-Item $m (Join-Path $stage "qml") -Recurse -Force }
    }
}
# Ensure Quick Controls/Templates/Layouts runtime DLLs are present (windeployqt may miss them when QML is dynamic)
$qtBin = Join-Path $QtDir "bin"
foreach ($pat in @("Qt6QuickControls2*.dll","Qt6QuickTemplates2*.dll","Qt6QuickLayouts*.dll","Qt6QuickDialogs2*.dll","Qt6QuickDialogs2Utils*.dll","Qt6QuickEffects*.dll")) {
    Get-ChildItem (Join-Path $qtBin $pat) -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike "*d.dll" } | ForEach-Object {
        Copy-Item $_.FullName (Join-Path $stage $_.Name) -Force
    }
}

$pluginsSrc = Join-Path $QtDir "plugins"
foreach ($p in @("platforms","imageformats","styles","iconengines")) {
    $srcp = Join-Path $pluginsSrc $p
    $dstp = Join-Path $stage "plugins\$p"
    if (Test-Path $srcp) {
        New-Item -ItemType Directory -Force -Path (Join-Path $stage "plugins") | Out-Null
        if (!(Test-Path $dstp)) { Copy-Item $srcp $dstp -Recurse -Force }
    }
}
# qt.conf so installed app finds bundled plugins/qml
@"
[Paths]
Plugins = plugins
Imports = qml
Qml2Imports = qml
"@ | Set-Content -Encoding ASCII (Join-Path $stage "qt.conf")

Write-Host "==> Locating WiX tools"
function Find-Wix {
    param([string]$Bin)
    # This project uses WiX v4+ authoring; WiX v3's candle.exe cannot compile it.
    if ($Bin -and (Test-Path (Join-Path $Bin "wix.exe"))) { return $Bin }
    $wix = Get-Command wix.exe -ErrorAction SilentlyContinue
    if ($wix) { return (Split-Path $wix.Source) }
    $dotnetWix = Join-Path $env:USERPROFILE ".dotnet\tools\wix.exe"
    if (Test-Path $dotnetWix) { return (Split-Path $dotnetWix) }
    return $null
}
$wix = Find-Wix $WixBin
if (!$wix) {
    Write-Warning "WiX v4+ not found. Staging completed at: $stage"
    Write-Warning "Install WiX with 'dotnet tool install --global wix --version 5.0.2' and re-run to produce the .msi."
    Write-Host "STAGED=$stage"
    exit 0
}

$outDir = Join-Path $root "installer\out"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$msi = Join-Path $outDir "RustbloxStudio-$Version.msi"
$wxs = Join-Path $root "installer\rustblox-studio.wxs"
$assetsWxs = Join-Path $root "installer\assets.wxs"
$objDir = Join-Path $root "installer\obj"
if (Test-Path $objDir) { Remove-Item -Recurse -Force $objDir }
New-Item -ItemType Directory -Force -Path $objDir | Out-Null

Write-Host "==> Building MSI (WiX v4+)"
$wixExe = Join-Path $wix "wix.exe"
# Ensure the matching UI extension is available (best-effort).
& $wixExe extension add WixToolset.UI.wixext/5.0.2 2>$null | Out-Null
& $wixExe build -arch x64 -ext WixToolset.UI.wixext -d StageDir=$stage -d ProductVersion=$Version -o $msi $wxs
if ($LASTEXITCODE -ne 0) { throw "wix build failed ($LASTEXITCODE)" }

Write-Host "==> MSI created: $msi"
"MSI=$msi"