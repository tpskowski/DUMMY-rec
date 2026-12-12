param([switch]$SkipBuild, [switch]$SmokeTest)
$ErrorActionPreference = 'Stop'
$oldPath = $env:Path
$root = (Get-Item -LiteralPath $PSScriptRoot).FullName
$scratch = Join-Path $root ('.build-' + [guid]::NewGuid().ToString('N'))
$work = $null

function Invoke-SetupProcess($File, $Arguments) {
    $p = Start-Process -FilePath $File -ArgumentList $Arguments -WindowStyle Hidden -Wait -PassThru
    if ($p.ExitCode) {
        if (Test-Path -LiteralPath "$scratch\setup.log") { Get-Content -LiteralPath "$scratch\setup.log" -Tail 18 }
        throw "$File failed with code $($p.ExitCode)"
    }
}

Push-Location -LiteralPath $root
try {
    $env:Path = "$HOME\.cargo\bin;$oldPath"
    if (!$SkipBuild) { .\build.ps1 }
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'dummy-rec').version
    $info = (Get-Item -LiteralPath dist\DUMMY-rec.exe).VersionInfo
    if (!$version -or $info.ProductVersion -cne $version -or $info.ProductName -cne 'DUMMY:rec') {
        throw 'Build the matching portable executable first.'
    }
    $sysroot = rustc --print sysroot
    Copy-Item -LiteralPath (Join-Path $sysroot 'share/doc/rust/COPYRIGHT-library.html') -Destination dist
    $work = New-Item -ItemType Directory -Path $scratch
    # Use a pinned portable compiler. No system installation or file associations.
    $bootstrap = Join-Path $scratch 'inno.exe'
    Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe' -OutFile $bootstrap
    if ((Get-FileHash -LiteralPath $bootstrap).Hash -ne '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0') {
        throw 'Inno Setup compiler checksum mismatch.'
    }
    Invoke-SetupProcess $bootstrap "/PORTABLE=1 /CURRENTUSER /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOICONS /DIR=""$scratch\compiler"""
    $iscc = Join-Path $scratch 'compiler\ISCC.exe'
    & $iscc /Qp "/DAppVersion=$version" "/O$scratch" installer\setup.iss
    if ($LASTEXITCODE) { throw 'Installer compilation failed.' }
    if ($SmokeTest) {
        $token = [guid]::NewGuid().ToString('N')
        & $iscc /Qp "/DAppVersion=$version" "/DSmokeTest=$token" "/O$scratch" /Ftest installer\setup.iss
        if ($LASTEXITCODE) { throw 'Test installer compilation failed.' }
        $folder = Join-Path $scratch 'Test install'
        $silent = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
        $defaults = "$silent /LOG=""$scratch\setup.log"" /DIR=""$folder"""
        $audio = Join-Path $scratch ('Audio samples ' + [char]0x97F3)
        $options = "$defaults /TASKS=""startmenu,desktopicon,addpath"" /RECORDINGS=""$audio"""
        $test = Join-Path $scratch 'test.exe'
        # The test build redirects PATH and its ownership marker to this disposable key.
        $keyName = "Software\DUMMY-rec-Test-$token"
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($keyName)
        try {
            $baseline = 'C:\bin;C:\other'
            $key.SetValue('Path', $baseline)
            Invoke-SetupProcess $test $defaults
            $expected = Join-Path $env:LOCALAPPDATA 'DUMMY-rec\Recordings'
            if (!(Select-String -LiteralPath "$scratch\setup.log" -SimpleMatch "Prefilled folder: $expected" -Quiet) -or
                (Select-String -LiteralPath "$folder\DUMMY-rec.install" -SimpleMatch 'Recordings=' -Quiet)) {
                throw 'Default folder should be displayed without pinning it to the installer account'
            }
            if (!(Test-Path "$folder\Start\DUMMY-rec.lnk") -or (Test-Path "$folder\Desktop\DUMMY-rec.lnk") -or
                $key.GetValue('Path') -cne $baseline) { throw 'Wrong default installer tasks' }
            # Simulate a different build with the same Windows version resource.
            $fixture = Join-Path $folder 'DUMMY-rec.exe'
            [IO.File]::AppendAllText($fixture, 'same-version smoke test')
            if ((Get-Item -LiteralPath $fixture).VersionInfo.FileVersion -ne $info.FileVersion) {
                throw 'Same-version fixture lost its version metadata'
            }
            Invoke-SetupProcess $test $options
            if ((Get-Content "$folder\DUMMY-rec.install" -Raw -Encoding UTF8) -cne "Recordings=$audio") { throw 'Wrong recording folder' }
            if ((Get-FileHash "$folder\DUMMY-rec.exe").Hash -ne (Get-FileHash dist\DUMMY-rec.exe).Hash) { throw 'Setup did not replace a different same-version binary' }
            foreach ($file in 'DUMMY-rec.install','Start\DUMMY-rec.lnk','Desktop\DUMMY-rec.lnk','licenses\LICENSE','licenses\THIRD-PARTY-NOTICES.txt','licenses\COPYRIGHT-library.html') {
                if (!(Test-Path -LiteralPath "$folder\$file")) { throw "Missing $file" }
            }
            if ((Get-Content -LiteralPath "$folder\DUMMY-rec.scope" -Raw) -cne 'user') { throw 'Incorrect upgrade scope' }
            # Exercise the updater's real arguments. Never pass /TASKS or /RECORDINGS
            # here: setup must restore both from the previous installation.
            $recovery = Join-Path $scratch 'recovery-requested.txt'
            foreach ($scenario in 'expired','locked','success') {
                $stage = '.dummy-update-' + [guid]::NewGuid().ToString('N')
                $arguments = "/SILENT /NORESTART /SUPPRESSMSGBOXES /CURRENTUSER /DIR=""$folder"" /DUMMYUPDATE=$stage"
                $ready = [Threading.EventWaitHandle]::new($false, 'ManualReset', "Local\DUMMY-rec-ready-$stage")
                $accepted = $null
                if ($scenario -ne 'expired') {
                    $accepted = [Threading.EventWaitHandle]::new($false, 'ManualReset', "Local\DUMMY-rec-ready-accept-$stage")
                }
                $locked = [IO.File]::Open($fixture, 'Open', 'Read', 'Read')
                try {
                    $upgrade = Start-Process -FilePath $test -ArgumentList $arguments -WindowStyle Hidden -PassThru
                    if ($accepted) {
                        if (!$ready.WaitOne(15000)) { throw 'Setup did not signal readiness' }
                        if ($upgrade.HasExited) { throw 'Setup did not wait for the recorder' }
                        [void]$accepted.Set()
                    }
                    if ($scenario -eq 'success') { $locked.Dispose() }
                    if (!$upgrade.WaitForExit(30000)) { throw "Setup stalled during $scenario" }
                } finally {
                    $locked.Dispose()
                    $ready.Dispose()
                    if ($accepted) { $accepted.Dispose() }
                }
                if (($upgrade.ExitCode -eq 0) -ne ($scenario -eq 'success')) {
                    throw "Unexpected setup result during $scenario ($($upgrade.ExitCode))"
                }
                if ($scenario -eq 'locked') {
                    if ((Get-Content -LiteralPath $recovery -Raw) -cne $stage) { throw 'Missing recovery on locked EXE' }
                    Remove-Item -LiteralPath $recovery
                } elseif (Test-Path -LiteralPath $recovery) { throw "Unexpected relaunch during $scenario" }
                if ((Get-FileHash $fixture).Hash -ne (Get-FileHash dist\DUMMY-rec.exe).Hash) { throw "Unexpected binary after $scenario" }
            }
            if ((Get-Content "$folder\DUMMY-rec.install" -Raw -Encoding UTF8) -cne "Recordings=$audio") { throw 'Upgrade changed recording defaults' }
            if (!(Test-Path "$folder\Start\DUMMY-rec.lnk") -or !(Test-Path "$folder\Desktop\DUMMY-rec.lnk") -or
                $key.GetValue('Path') -cne "$baseline;$folder") { throw 'Upgrade changed tasks or PATH' }
            'keep' | Set-Content -LiteralPath "$folder\user-data.txt"
            Invoke-SetupProcess $test $options
            if ($key.GetValue('Path') -cne "$baseline;$folder" -or $key.GetValueKind('Path') -ne 'String') { throw 'Incorrect PATH after upgrade' }
            Invoke-SetupProcess "$folder\unins000.exe" $silent
            if ($key.GetValue('Path') -cne $baseline -or $key.GetValue('PathEntry')) { throw 'PATH cleanup failed' }
            $existing = $baseline + ';"' + $folder.ToUpperInvariant() + '\"'
            $key.SetValue('Path', $existing, [Microsoft.Win32.RegistryValueKind]::ExpandString)
            Invoke-SetupProcess $test "$defaults /TASKS=""desktopicon,addpath"""
            if (Test-Path "$folder\Start\DUMMY-rec.lnk") { throw 'Start menu opt-out failed' }
            Invoke-SetupProcess "$folder\unins000.exe" $silent
            if ($key.GetValue('Path') -cne $existing) { throw 'Pre-existing PATH entry changed' }
        } finally {
            $key.Dispose()
            [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKey($keyName)
        }
        if ((Get-Content -LiteralPath "$folder\user-data.txt") -ne 'keep' -or
            (Get-ChildItem -LiteralPath $folder -Force | Where-Object Name -ne 'user-data.txt')) {
            throw 'Uninstall did not preserve exactly the user file.'
        }
        Write-Host 'Installer smoke test passed.'
    }
    # Publish atomically, leaving the previous setup intact if it is in use.
    $setup = Join-Path $scratch 'DUMMY-rec-Setup.exe'
    $destination = Join-Path $root 'dist\DUMMY-rec-Setup.exe'
    if ([IO.File]::Exists($destination)) {
        [IO.File]::Replace($setup, $destination, [System.Management.Automation.Language.NullString]::Value)
    } else {
        [IO.File]::Move($setup, $destination)
    }
    foreach ($file in 'DUMMY-rec.exe','DUMMY-rec-Setup.exe') {
        $hash = (Get-FileHash -LiteralPath "dist\$file").Hash.ToLowerInvariant()
        "$hash  $file" | Set-Content -Encoding ascii -LiteralPath "dist\$file.sha256"
    }
    Write-Host "Built $root\dist\DUMMY-rec-Setup.exe"
} finally {
    $env:Path = $oldPath
    Pop-Location
    if ($work -and (Test-Path -LiteralPath $scratch)) {
        $dir = Get-Item -LiteralPath $scratch -Force
        if ($dir.FullName -ne $scratch -or $dir.Parent.FullName -ne $root -or
            $dir.Name -notmatch '^\.build-[a-f0-9]{32}$' -or
            ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected installer directory, skipped cleanup of $scratch"
        }
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force
    }
}
