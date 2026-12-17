param(
    [Parameter(Mandatory)]
    [string] $OutputDirectory,
    [switch] $Offline
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).ProviderPath
$project = Join-Path $root 'dotnet/SharedYAML.csproj'
$probeFiles = Join-Path $root 'dotnet/verification'
$version = ([xml](Get-Content -LiteralPath $project -Raw)).Project.PropertyGroup.Version
$filename = "SharedYAML.$version.nupkg"
$package = Join-Path $OutputDirectory $filename
$framework = 'net8.0'

$restore = @()
$cargoNetwork = @()
if ($Offline) {
    $localFeed = Join-Path $HOME '.nuget/packages'
    $restore = @('--source', $localFeed, '-p:NuGetAudit=false')
    $cargoNetwork = @('--offline')
}

dotnet restore $project --locked-mode @restore
if ($LASTEXITCODE -ne 0) { throw 'NuGet dependency restore failed.' }
dotnet pack $project -c Release --no-restore -o $OutputDirectory -p:ContinuousIntegrationBuild=true
if ($LASTEXITCODE -ne 0) { throw 'Creating the NuGet archive failed.' }

$archive = [IO.Compression.ZipFile]::OpenRead($package)
try {
    foreach ($required in @('README.md', 'LICENSE', 'SharedYAML.nuspec', "lib/$framework/SharedYAML.dll", "lib/$framework/SharedYAML.xml")) {
        if (-not $archive.GetEntry($required)) { throw "Package is missing $required." }
    }
    $unexpected = @($archive.Entries.FullName | Where-Object {
        $_ -cnotin @('README.md', 'LICENSE', 'SharedYAML.nuspec', "lib/$framework/SharedYAML.dll",
            "lib/$framework/SharedYAML.xml", '[Content_Types].xml', '_rels/.rels') -and
        $_ -cnotmatch '^package/services/metadata/core-properties/[^/]+\.psmdcp$'
    })
    if ($unexpected.Count) { throw "Unexpected package content: $($unexpected -join ', ')" }
    $metadataReader = [IO.StreamReader]::new($archive.GetEntry('SharedYAML.nuspec').Open())
    try { $manifest = ([xml]$metadataReader.ReadToEnd()).package.metadata }
    finally { $metadataReader.Dispose() }
    $dependencies = @($manifest.dependencies.group.dependency)
    if ($manifest.id -cne 'SharedYAML' -or $manifest.version -cne $version -or
        $manifest.license.'#text' -cne 'MIT' -or $manifest.license.type -cne 'expression' -or
        $manifest.readme -cne 'README.md' -or $manifest.repository.url -cne 'https://github.com/kannagi0303/SharedYAML' -or
        -not $manifest.authors -or -not $manifest.description -or
        $dependencies.Count -ne 1 -or $dependencies[0].id -cne 'YamlDotNet' -or
        $dependencies[0].version -cne '18.1.1') {
        throw 'The NuGet metadata or direct dependency differs from the release contract.'
    }
    foreach ($name in @('README.md', 'LICENSE')) {
        $entry = $archive.GetEntry($name).Open()
        try {
            $packedHash = (Get-FileHash -InputStream $entry -Algorithm SHA256).Hash
            $sourceHash = (Get-FileHash -LiteralPath (Join-Path $root $name) -Algorithm SHA256).Hash
            if ($packedHash -cne $sourceHash) { throw "$name differs from the repository file." }
        } finally { $entry.Dispose() }
    }
} finally { $archive.Dispose() }

$tempRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$fixture = Join-Path $tempRoot ("shared-yaml-nuget-" + [guid]::NewGuid().ToString('n').Substring(0, 8))
New-Item -ItemType Directory -Path $fixture | Out-Null
$consumerDir = New-Item -ItemType Directory -Path (Join-Path $fixture 'dotnet')
Copy-Item -LiteralPath (Join-Path $probeFiles 'dotnet/Probe.csproj'), (Join-Path $probeFiles 'dotnet/Program.cs') -Destination $consumerDir.FullName
$data = Join-Path $fixture 'data'
New-Item -ItemType Directory -Path $data | Out-Null

$source = [Security.SecurityElement]::Escape((Resolve-Path -LiteralPath $OutputDirectory).ProviderPath)
$feed = if ($Offline) { [Security.SecurityElement]::Escape($localFeed) } else { 'https://api.nuget.org/v3/index.json' }
$config = Join-Path $fixture 'NuGet.Config'
@"
<configuration>
  <packageSources>
    <clear />
    <add key="verified-package" value="$source" />
    <add key="nuget.org" value="$feed" />
  </packageSources>
  <packageSourceMapping>
    <packageSource key="verified-package"><package pattern="SharedYAML" /></packageSource>
    <packageSource key="nuget.org"><package pattern="*" /></packageSource>
  </packageSourceMapping>
</configuration>
"@ | Set-Content -LiteralPath $config -Encoding utf8NoBOM

$consumer = Join-Path $fixture 'dotnet/Probe.csproj'
$restore = @('--configfile', $config)
if ($Offline) { $restore += '-p:NuGetAudit=false' }
dotnet restore $consumer @restore --packages (Join-Path $fixture 'packages') "-p:SharedYamlVersion=$version"
if ($LASTEXITCODE -ne 0) { throw 'Installing the verified local package failed.' }
dotnet build $consumer -c Release --no-restore "-p:SharedYamlVersion=$version"
if ($LASTEXITCODE -ne 0) { throw 'The external .NET consumer did not build.' }
cargo build --locked @cargoNetwork --manifest-path (Join-Path $probeFiles 'rust/Cargo.toml') --target-dir (Join-Path $fixture 'rust/target')
if ($LASTEXITCODE -ne 0) { throw 'The local Rust consumer did not build.' }

& (Join-Path $fixture 'dotnet/bin/Release/net8.0/Probe.exe') verify $data (Join-Path $fixture 'rust/target/debug/shared-yaml-nuget-rust-probe.exe')
if ($LASTEXITCODE -ne 0) { throw 'The external NuGet and Rust interoperability test failed.' }
$checksum = (Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash
"Verified NuGet package $filename [$checksum]"
if ($env:GITHUB_OUTPUT) {
    @("version=$version", "filename=$filename", "sha256=$checksum") | Add-Content -LiteralPath $env:GITHUB_OUTPUT
}
