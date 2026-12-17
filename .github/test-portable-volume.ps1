param([Parameter(Mandatory)][ValidateSet('FAT32','exFAT')][string]$FileSystem)

$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Run only on a disposable GitHub-hosted Windows runner.'
}

# Create an empty image. Never select a disk by number or drive letter.
$image = Join-Path $env:RUNNER_TEMP "$([guid]::NewGuid()).vhdx"
if (Test-Path -LiteralPath $image) { throw 'Image already exists.' }
"create vdisk file=`"$image`" maximum=256 type=expandable" | diskpart.exe
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $image)) { throw 'Image creation failed.' }
try {
    $disk = Mount-DiskImage -ImagePath $image -PassThru | Get-Disk
    if (@($disk).Count -ne 1 -or $disk.IsBoot -or $disk.IsSystem -or $disk.Size -ne 256MB -or
        $disk.PartitionStyle -ne 'RAW' -or $disk.BusType -ne 'File Backed Virtual') {
        throw 'Expected a new blank virtual disk.'
    }
    $partition = $disk | Initialize-Disk -PartitionStyle MBR -PassThru |
        New-Partition -UseMaximumSize -AssignDriveLetter
    $volume = Format-Volume -Partition $partition -FileSystem $FileSystem -Confirm:$false
    if ($volume.FileSystem -ne $FileSystem -or !$volume.DriveLetter) { throw 'Unexpected test volume.' }
    $root = New-Item -ItemType Directory "$($volume.DriveLetter):\portable"
    $probe = Resolve-Path target/interop/debug/shared-yaml-nuget-rust-probe.exe
    dotnet run --no-build --project dotnet/verification/dotnet/Probe.csproj -- portable $root.FullName $probe.Path
    if ($LASTEXITCODE) { throw "Interop failed on $FileSystem." }
}
finally {
    Dismount-DiskImage -ImagePath $image
}
