param(
    [switch] $AllowDirty,
    [switch] $Offline
)

$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../rust')
try {
    $cargoNetwork = @()
    if ($Offline) { $cargoNetwork += '--offline' }
    $packageArgs = @('--locked') + $cargoNetwork
    if ($AllowDirty) { $packageArgs += '--allow-dirty' }

    $metadataJson = cargo metadata --locked --no-deps --format-version 1 @cargoNetwork
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the crate metadata.' }
    $metadata = $metadataJson | ConvertFrom-Json
    $package = $metadata.packages | Where-Object name -eq 'shared-yaml'
    $baseName = "$($package.name)-$($package.version)"
    cargo package @packageArgs
    if ($LASTEXITCODE -ne 0) { throw 'Cargo package verification failed.' }

    $packageDirectory = Join-Path $metadata.target_directory 'package'
    $archive = Join-Path $packageDirectory "$baseName.crate"
    $entries = @(tar -tzf $archive)
    if ($LASTEXITCODE -ne 0) { throw 'Could not inspect the crate archive.' }
    $prefix = "$baseName/"
    foreach ($entry in $entries) {
        if (-not $entry.StartsWith($prefix, [StringComparison]::Ordinal)) {
            throw "Unexpected package root: $entry"
        }
        $relative = $entry.Substring($prefix.Length)
        if ($relative -cnotmatch '^(\.cargo_vcs_info\.json|Cargo\.toml(\.orig)?|Cargo\.lock|LICENSE|README\.md|src/[^/]+)$') {
            throw "Unexpected path in the public package: $relative"
        }
    }
    foreach ($required in @('README.md', 'LICENSE')) {
        if ($entries -cnotcontains "$prefix$required") {
            throw "Missing from the public package: $required"
        }
    }
    Get-FileHash -LiteralPath $archive -Algorithm SHA256 | Format-List Algorithm, Hash

    $consumer = Join-Path ([IO.Path]::GetTempPath()) ("shared-yaml-consumer-" + [guid]::NewGuid().ToString('n'))
    $source = Join-Path $consumer 'src'
    New-Item -ItemType Directory -Path $consumer, $source | Out-Null
    $dependency = (Join-Path $packageDirectory $baseName).Replace('\', '/') | ConvertTo-Json -Compress
    @"
[package]
name = "shared-yaml-package-check"
version = "0.0.0"
edition = "2024"

[dependencies]
shared-yaml = { path = $dependency }
"@ | Set-Content -LiteralPath (Join-Path $consumer 'Cargo.toml') -Encoding utf8NoBOM
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'rust-package-consumer.rs') -Destination (Join-Path $source 'main.rs')
    $data = Join-Path $consumer 'fixture'
    New-Item -ItemType Directory -Path $data | Out-Null
    cargo run --manifest-path (Join-Path $consumer 'Cargo.toml') @cargoNetwork -- verify $data
    if ($LASTEXITCODE -ne 0) { throw 'The external consumer failed.' }
} finally {
    Pop-Location
}
