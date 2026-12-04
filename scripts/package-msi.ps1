param([ValidateSet('debug','release')]$ProfileName='release', [ValidateSet('x64','arm64')][Parameter(Mandatory)]$Arch)
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/.."
$argsBuild = @('build','--locked'); if ($ProfileName -eq 'release') { $argsBuild += '--release' }
& cargo @argsBuild
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$version = (Select-String '^version = "([^"]+)"' Cargo.toml | Select-Object -First 1).Matches.Groups[1].Value
$binary = (Resolve-Path "target/$ProfileName/copilot-proxy-rs.exe").Path
$tools = Join-Path (Resolve-Path target) wix-tools
$env:DOTNET_ROLL_FORWARD = 'Major'
if (!(Test-Path "$tools/wix.exe")) {
    dotnet tool install wix --tool-path $tools --version 5.0.2
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
New-Item -ItemType Directory -Force dist | Out-Null
& "$tools/wix.exe" build packaging/windows.wxs -arch $Arch -d "Version=$version" -d "Binary=$binary" -pdbtype none -o "dist/copilot-proxy-windows-$Arch.msi"
exit $LASTEXITCODE
