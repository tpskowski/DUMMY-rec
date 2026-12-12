# Build the portable app without touching any existing Cargo target directory.
$ErrorActionPreference = 'Stop'
$oldPath = $env:Path
$oldTarget = $env:CARGO_TARGET_DIR
$oldBuild = $env:CARGO_BUILD_BUILD_DIR
$root = (Get-Item -LiteralPath $PSScriptRoot).FullName
$scratch = Join-Path $root ('.build-' + [guid]::NewGuid().ToString('N'))

function Invoke-RecorderCargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) {
        throw "cargo $args failed with exit code $LASTEXITCODE"
    }
}

$work = $null
Push-Location -LiteralPath $root
try {
    $work = New-Item -ItemType Directory -Path $scratch
    $env:Path = "$HOME\.cargo\bin;$oldPath"
    $env:CARGO_TARGET_DIR = $scratch
    $env:CARGO_BUILD_BUILD_DIR = $scratch

    Invoke-RecorderCargo fmt --all '--' --check
    Invoke-RecorderCargo clippy --locked --workspace --all-targets '--' -D warnings
    Invoke-RecorderCargo test --locked --workspace
    Invoke-RecorderCargo test --locked --workspace --release
    Invoke-RecorderCargo build --locked --release

    # Publish only after every check passes. A locked executable leaves the old build intact.
    $binary = Join-Path $scratch 'release\dummy-rec.exe'
    $dist = Join-Path $root 'dist'
    [IO.Directory]::CreateDirectory($dist) | Out-Null
    $destination = Join-Path $dist 'DUMMY-rec.exe'
    if ([IO.File]::Exists($destination)) {
        # Do not move a potentially mapped executable into the cleanup tree.
        # PowerShell converts a plain $null string argument to an empty path.
        [IO.File]::Replace($binary, $destination, [System.Management.Automation.Language.NullString]::Value)
    } else {
        [IO.File]::Move($binary, $destination)
    }
    Write-Host "Built $destination"
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CARGO_BUILD_BUILD_DIR = $oldBuild
    $env:Path = $oldPath
    Pop-Location
    if ($work -and (Test-Path -LiteralPath $scratch)) {
        $dir = Get-Item -LiteralPath $scratch -Force
        if ($dir.FullName -ne $scratch -or $dir.Parent.FullName -ne $root -or
            $dir.Name -notmatch '^\.build-[a-f0-9]{32}$' -or
            ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected build directory, skipped cleanup of $scratch"
        }
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force
    }
}
