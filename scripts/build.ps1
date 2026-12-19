[CmdletBinding()]
param(
    [switch]$Package,
    [switch]$WithAgent,
    [switch]$DebugBuild,
    [switch]$NoZip,
    [string]$TargetDirectory = 'target'
)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Push-Location $projectRoot
try {
    $buildDirectory = if ([System.IO.Path]::IsPathRooted($TargetDirectory)) { $TargetDirectory } else { Join-Path $projectRoot $TargetDirectory }
    $profileName = if ($DebugBuild) { 'debug' } else { 'release' }
    $cargoArgs = @('build', '--locked')
    if (-not $DebugBuild) { $cargoArgs += '--release' }
    $cargoArgs += @('-p', 'rshell', '--bins', '--target-dir', $buildDirectory)
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "$profileName build failed (exit $LASTEXITCODE)" }
    $profileDirectory = Join-Path $buildDirectory $profileName
    if ($WithAgent) { & (Join-Path $PSScriptRoot 'build-agent-sdk.ps1') -OutputDirectory $profileDirectory }
    $executable = Join-Path $profileDirectory 'rshell.exe'
    $cliExecutable = Join-Path $profileDirectory 'rshell-cli.exe'
    $shellExecutable = Join-Path $profileDirectory 'rshell-shell.exe'
    foreach ($required in @($executable, $cliExecutable, $shellExecutable)) {
        if (-not (Test-Path -LiteralPath $required)) { throw "Required executable missing: $required" }
    }
    Write-Host "Executable: $executable"
    Write-Host "CLI: $cliExecutable"
    Write-Host "Built-in shell: $shellExecutable"
    if ($Package) {
        $distDirectory = Join-Path $projectRoot 'dist'
        $version = [regex]::Match((Get-Content 'Cargo.toml' -Raw), '(?ms)^\[workspace\.package\]\s*.*?^version\s*=\s*"([^"]+)"').Groups[1].Value
        $flavor = if ($DebugBuild) {
            if ($WithAgent) { 'debug-full' } else { 'debug' }
        } else {
            if ($WithAgent) { 'full' } else { 'portable' }
        }
        $bundleName = "RShell-$version-windows-x64-$flavor"
        $bundleDirectory = Join-Path $distDirectory $bundleName
        $zipPath = Join-Path $distDirectory ($bundleName + '.zip')
        $checksumPath = $zipPath + '.sha256'
        if (Test-Path -LiteralPath $bundleDirectory) { Remove-Item -LiteralPath $bundleDirectory -Recurse -Force }
        if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
        if (Test-Path -LiteralPath $checksumPath) { Remove-Item -LiteralPath $checksumPath -Force }
        New-Item -ItemType Directory -Path (Join-Path $bundleDirectory 'licenses') -Force | Out-Null
        New-Item -ItemType Directory -Path (Join-Path $bundleDirectory 'packaging\windows') -Force | Out-Null
        Copy-Item -LiteralPath $executable -Destination $bundleDirectory
        Copy-Item -LiteralPath $cliExecutable -Destination $bundleDirectory
        Copy-Item -LiteralPath $shellExecutable -Destination $bundleDirectory
        if ($WithAgent) { Copy-Item -LiteralPath (Join-Path $profileDirectory 'agent-sdk') -Destination $bundleDirectory -Recurse }
        Copy-Item -LiteralPath (Join-Path $projectRoot 'README.md') -Destination $bundleDirectory
        Copy-Item -LiteralPath (Join-Path $projectRoot 'LICENSE') -Destination $bundleDirectory
        $planDocument = Join-Path $projectRoot 'Rust重写Xshell工具方案.md'
        if (Test-Path -LiteralPath $planDocument) {
            Copy-Item -LiteralPath $planDocument -Destination $bundleDirectory
        } else {
            Write-Warning "Plan document missing; portable package omits $planDocument"
        }
        $docsDirectory = Join-Path $projectRoot 'docs'
        if (Test-Path -LiteralPath $docsDirectory -PathType Container) {
            $bundleDocs = New-Item -ItemType Directory -Path (Join-Path $bundleDirectory 'docs')
            Get-ChildItem -LiteralPath $docsDirectory -Filter '*.md' -File |
                Copy-Item -Destination $bundleDocs.FullName
        }
        Copy-Item -LiteralPath (Join-Path $projectRoot 'packaging\windows\README.md') -Destination (Join-Path $bundleDirectory 'packaging\windows')
        Copy-Item -LiteralPath (Join-Path $projectRoot 'packaging\windows\PORTABLE.md') -Destination (Join-Path $bundleDirectory 'START-HERE.md')
        Copy-Item -LiteralPath (Join-Path $projectRoot 'crates\rshell-app\assets\fonts\LICENSE.txt') -Destination (Join-Path $bundleDirectory 'licenses\Geist-OFL.txt')
        Copy-Item -LiteralPath (Join-Path $projectRoot 'crates\rshell-app\assets\lucide\LICENSE') -Destination (Join-Path $bundleDirectory 'licenses\Lucide.txt')
        Copy-Item -LiteralPath (Join-Path $projectRoot 'crates\rshell-app\assets\licenses\rubash-MIT.txt') -Destination (Join-Path $bundleDirectory 'licenses\rubash-MIT.txt')
        if ($DebugBuild -or $NoZip) {
            Write-Host "Portable directory: $bundleDirectory"
        } else {
            Compress-Archive -LiteralPath $bundleDirectory -DestinationPath $zipPath -Force
            $hash = Get-FileHash -LiteralPath $zipPath -Algorithm SHA256
            "$($hash.Hash)  $([System.IO.Path]::GetFileName($zipPath))" | Set-Content -LiteralPath $checksumPath -Encoding ascii
            Write-Host "Portable test package: $zipPath"
        }
    }
} finally { Pop-Location }
