param(
    [Parameter(Mandatory = $true)]
    [string]$IdentityName,

    [Parameter(Mandatory = $true)]
    [string]$Publisher,

    [Parameter(Mandatory = $true)]
    [string]$PublisherDisplayName,

    [string]$Version = "0.2.0.0",

    [string]$OutFile = ""
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $ScriptDir
if (-not $OutFile) {
    $OutFile = Join-Path $RepoRoot "dist\MultiCopy.msix"
}

$KitsBin = "C:\Program Files (x86)\Windows Kits\10\bin"
$MakeAppx = Get-ChildItem $KitsBin -Recurse -Filter "makeappx.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\makeappx\.exe$" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName
$MakePri = Get-ChildItem $KitsBin -Recurse -Filter "makepri.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\makepri\.exe$" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName

if (-not $MakeAppx -or -not $MakePri) {
    throw "Could not find Windows SDK x64 makeappx.exe / makepri.exe under $KitsBin"
}

$ExePath = Join-Path $RepoRoot "target\release\multicopy.exe"
if (-not (Test-Path $ExePath)) {
    Write-Host "Building MultiCopy release binary..."
    Push-Location $RepoRoot
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    } finally {
        Pop-Location
    }
}

$Stage = Join-Path $env:TEMP ("multicopy_msix_stage_" + [guid]::NewGuid().ToString("N"))
$AssetsStage = Join-Path $Stage "Assets"
New-Item -ItemType Directory -Force -Path $AssetsStage | Out-Null

try {
    Copy-Item $ExePath (Join-Path $Stage "MultiCopy.exe") -Force
    Copy-Item (Join-Path $ScriptDir "assets\*.png") $AssetsStage -Force

    $Template = Get-Content (Join-Path $ScriptDir "AppxManifest.template.xml") -Raw -Encoding UTF8
    $Manifest = $Template `
        -replace '\{\{IDENTITY_NAME\}\}', [System.Security.SecurityElement]::Escape($IdentityName) `
        -replace '\{\{PUBLISHER\}\}', [System.Security.SecurityElement]::Escape($Publisher) `
        -replace '\{\{PUBLISHER_DISPLAY_NAME\}\}', [System.Security.SecurityElement]::Escape($PublisherDisplayName) `
        -replace '\{\{VERSION\}\}', [System.Security.SecurityElement]::Escape($Version)

    $ManifestPath = Join-Path $Stage "AppxManifest.xml"
    [System.IO.File]::WriteAllText($ManifestPath, $Manifest, (New-Object System.Text.UTF8Encoding($false)))

    $PriConfig = Join-Path $Stage "priconfig.xml"
    & $MakePri createconfig /cf $PriConfig /dq en-US /o | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "makepri createconfig failed" }

    $PriOut = Join-Path $Stage "resources.pri"
    & $MakePri new /pr $Stage /cf $PriConfig /mn $ManifestPath /of $PriOut /o | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "makepri new failed" }

    Remove-Item $PriConfig -Force -ErrorAction SilentlyContinue

    $OutDir = Split-Path -Parent $OutFile
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

    & $MakeAppx pack /o /d $Stage /p $OutFile | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed" }

    $SizeMb = [math]::Round((Get-Item $OutFile).Length / 1MB, 2)
    Write-Host "PACKED STORE MSIX: $OutFile ($SizeMb MB)"
} finally {
    Remove-Item $Stage -Recurse -Force -ErrorAction SilentlyContinue
}
