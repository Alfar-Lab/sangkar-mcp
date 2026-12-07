#!/usr/bin/env pwsh
# Integration test for install.ps1, the Windows installer's counterpart of scripts/test-install.sh and
# the same shape case for case. Every case runs the installer against a fake release under a temp
# directory: a fixture zip holding one sangkar.exe, one SHA256SUMS for the whole release, and a
# `schtasks` shim first on PATH that records its arguments instead of registering a task. -FromFixture
# is the only test seam; no cmdlet is shadowed and nothing is piped into `iex`. Nothing on the host
# changes except the user PATH value the installer writes, restored in the `finally`.
#
#   pwsh -NoProfile -File scripts/test-install.ps1
#
# A Windows host runs install.ps1 itself. Anywhere else Assert-Platform reads a non-Windows OS and exits
# in one line, so every case but the refusal would prove only that line; there the cases run a copy of
# install.ps1 whose single OS read is replaced, and the `host stub` checks prove that copy differs in
# that one line and nothing else. The refusal case always runs the unmodified file.
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# A native command writing to stderr is a result to inspect, not an abort: the installer's diagnostics go
# to the success stream, and this keeps a pwsh default from turning the merged copy into an exception.
$PSNativeCommandUseErrorActionPreference = $false

$root = Split-Path -Parent $PSScriptRoot
$installer = Join-Path $root 'install.ps1'
if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) {
    Write-Output "no install.ps1 at $installer"
    Write-Output '1 of 1 checks failed'
    exit 1
}

$onWindows = ([System.Environment]::OSVersion.Platform -eq [System.PlatformID]::Win32NT)
$version = '0.1.0'
$archiveArch = 'x86_64-pc-windows-msvc'
$zipName = "sangkar-$version-$archiveArch.zip"
$linuxName = "sangkar-$version-x86_64-unknown-linux-gnu.tar.gz"
$taskName = 'Sangkar'
$markerName = '.sangkar-install-task'
$body = 'sangkar fixture 0.1.0'

# The child that runs the subject: `exit 1` inside install.ps1 would end this harness if it were dot-sourced
# or called in-process, and every case needs the status back.
$pwsh = Join-Path $PSHOME ('pwsh' + $(if ($onWindows) { '.exe' } else { '' }))
if (-not (Test-Path -LiteralPath $pwsh -PathType Leaf)) { $pwsh = (Get-Process -Id $PID).Path }
$script:originalPath = $env:PATH

$base = Join-Path ([IO.Path]::GetTempPath()) ('sangkar-ps-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $base | Out-Null

$script:checks = 0
$script:fails = 0
$script:case = @{}
$script:out = ''
$script:rc = 0

function Expect {
    # One check, TAP-shaped like `expect` in scripts/test-install.sh: a description and a condition
    # evaluated here, so a condition that throws is a failed check rather than an aborted run. -Skip is
    # TAP's skip directive, for a check this platform cannot answer.
    param([string] $Description, [scriptblock] $Condition, [string] $Skip = '')
    $script:checks++
    if ($Skip) {
        Write-Output ('ok {0} - {1} # skip: {2}' -f $script:checks, $Description, $Skip)
        return
    }
    $passed = $false
    try { $passed = [bool](& $Condition) } catch { $passed = $false }
    if ($passed) {
        Write-Output ('ok {0} - {1}' -f $script:checks, $Description)
    } else {
        $script:fails++
        Write-Output ('not ok {0} - {1}' -f $script:checks, $Description)
    }
}

function Out-Lines {
    return @($script:out -split "\r?\n" | Where-Object { $_ -ne '' })
}

function Has {
    # A substring of the run's output, both streams.
    param([string] $Needle)
    return $script:out.Contains($Needle)
}

function Log-Lines {
    # What the shim recorded for the run, one line per call. A Windows .cmd logs the raw command tail,
    # where PowerShell's quoting of an argument that itself holds quotes survives as \" — unescaped here
    # so both shims record the same text.
    if (-not (Test-Path -LiteralPath $script:log)) { return @() }
    return @(Get-Content -LiteralPath $script:log | ForEach-Object { $_ -replace '\\"', '"' })
}

function Logged {
    param([string] $Needle)
    foreach ($line in Log-Lines) {
        if ($line.Contains($Needle)) { return $true }
    }
    return $false
}

function Before {
    # The first line matching $First comes before the first line matching $Second in the call log.
    param([string] $First, [string] $Second)
    $lines = @(Log-Lines)
    $a = -1
    $b = -1
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($a -lt 0 -and $lines[$i].Contains($First)) { $a = $i }
        if ($b -lt 0 -and $lines[$i].Contains($Second)) { $b = $i }
    }
    return ($a -ge 0 -and $b -ge 0 -and $a -lt $b)
}

function Get-UserPath {
    return [string] [System.Environment]::GetEnvironmentVariable('Path', 'User')
}

function New-HostStub {
    # The copy the cases run on a non-Windows host: install.ps1 with its single OS read replaced, so
    # Assert-Platform still runs and still gates everything after it. Exactly one line, asserted here and
    # checked again below, so the copy cannot drift from the file under test without a red run.
    param([string] $Source, [string] $Directory)
    $text = Get-Content -LiteralPath $Source -Raw
    $needle = '    $os = [System.Environment]::OSVersion.Platform'
    $found = ([regex]::Matches($text, [regex]::Escape($needle))).Count
    if ($found -ne 1) { throw "the host stub needs exactly one '$needle' line in install.ps1, found $found" }
    $replacement = '    $os = [System.PlatformID]::Win32NT  # host stub: the only line this copy replaces'
    $stub = Join-Path $Directory 'install.ps1'
    New-Item -ItemType Directory -Force -Path $Directory | Out-Null
    Set-Content -LiteralPath $stub -Value $text.Replace($needle, $replacement) -NoNewline
    return $stub
}

function New-Case {
    # A fresh temp tree per case, as `new_case` in scripts/test-install.sh: its own profile, its own
    # LOCALAPPDATA and so its own daemon home, its own -BinDir and its own fixture directory. -BinDir is
    # deliberately not created: the installer makes it, and the refusal cases assert it never appears.
    param([string] $Name)
    $dir = Join-Path $base $Name
    $case = @{
        Home       = Join-Path $dir 'userprofile'
        Local      = Join-Path $dir 'localappdata'
        Bin        = Join-Path $dir 'bin'
        Fixtures   = Join-Path $dir 'fixtures'
        Stage      = Join-Path $dir 'stage'
        Out        = Join-Path $dir 'out.txt'
        Dest       = Join-Path (Join-Path $dir 'bin') 'sangkar.exe'
        Marker     = Join-Path (Join-Path $dir 'bin') $markerName
        DaemonHome = Join-Path (Join-Path $dir 'localappdata') 'sangkar'
    }
    foreach ($key in 'Home', 'Local', 'Fixtures', 'Stage') {
        New-Item -ItemType Directory -Force -Path $case[$key] | Out-Null
    }
    $script:case = $case
    $script:out = ''
    $script:rc = 0
}

function Get-Sha256 {
    param([string] $Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function New-Archive {
    # The release asset the installer expects: one member, at the archive root.
    param([string] $Member = 'sangkar.exe', [string] $Text = '')
    if (-not $Text) { $Text = $script:body }
    $staging = Join-Path $script:case.Stage ('member-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    Set-Content -LiteralPath (Join-Path $staging $Member) -Value $Text -NoNewline
    $archive = Join-Path $script:case.Fixtures $zipName
    Remove-Item -LiteralPath $archive -Force -ErrorAction SilentlyContinue
    Compress-Archive -LiteralPath (Join-Path $staging $Member) -DestinationPath $archive
    return $archive
}

function Set-Sums {
    # One SHA256SUMS for the whole release, as a release publishes it: the other platform's line first,
    # with a digest of 64 zeros, then this archive's. Only an exact file-name lookup installs anything, so
    # a match by position or by digest alone fails every case that uses this file.
    param([string] $Digest)
    $foreign = ('0' * 64) + "  $linuxName"
    $own = "$Digest  $zipName"
    Set-Content -LiteralPath (Join-Path $script:case.Fixtures 'SHA256SUMS') -Value @($foreign, $own)
}

function Run {
    # The subject in its own process, with the case's environment: temp profile, temp LOCALAPPDATA, and a
    # PATH whose first entry is the shim directory. The release and download URLs point at a closed port,
    # so a case that forgot -FromFixture fails instead of reaching GitHub.
    param([string[]] $Arguments = @(), [string] $Subject = '', [string] $Arch = 'AMD64')
    if (-not $Subject) { $Subject = $script:subject }
    Remove-Item -LiteralPath $script:log -Force -ErrorAction SilentlyContinue
    $env:HOME = $script:case.Home
    $env:USERPROFILE = $script:case.Home
    $env:LOCALAPPDATA = $script:case.Local
    $env:PROCESSOR_ARCHITECTURE = $Arch
    $env:SANGKAR_HOME = ''
    $env:SANGKAR_API_URL = 'http://127.0.0.1:9/releases'
    $env:SANGKAR_DOWNLOAD_BASE = 'http://127.0.0.1:9/download'
    $path = $script:fake + [IO.Path]::PathSeparator + $script:originalPath
    # Both spellings, because PowerShell on a POSIX host looks a command up with PATH and a .NET read of
    # `Path` is a different variable name there. On Windows the two are one variable.
    $env:Path = $path
    $env:PATH = $path
    if ($onWindows) {
        # Check the command the installer would actually run, not every application on PATH.
        $resolved = Get-Command -Name 'schtasks' -ErrorAction SilentlyContinue
        $expected = Join-Path $script:fake 'schtasks.cmd'
        if ($resolved.CommandType -ne 'Application' -or $resolved.Source -ne $expected) {
            throw "the schtasks shim is not first on PATH; schtasks resolves to $(if ($resolved) { $resolved.Source } else { 'nothing' })"
        }
    }
    & $pwsh -NoProfile -File $Subject @Arguments > $script:case.Out 2>&1
    $script:rc = $LASTEXITCODE
    $script:out = [string] (Get-Content -LiteralPath $script:case.Out -Raw -ErrorAction SilentlyContinue)
}

# `schtasks` is called unqualified by the installer, the way install.sh calls systemctl, so a shim first on
# PATH is the one that answers. Two files, one per naming rule: a Windows host resolves a bare `schtasks`
# through PATHEXT (so `.cmd`), a POSIX host resolves that exact name (so `schtasks` itself). Both append to
# one log, so a case reads the same evidence on either host.
$script:fake = Join-Path $base 'fakebin'
$script:log = Join-Path $base 'schtasks.log'
New-Item -ItemType Directory -Force -Path $script:fake | Out-Null

$posixShim = @'
#!/bin/sh
# Records the call instead of registering a task.
printf 'schtasks %s\n' "$*" >> '__LOG__'
exit 0
'@
Set-Content -LiteralPath (Join-Path $script:fake 'schtasks') -Value $posixShim.Replace('__LOG__', $script:log) -NoNewline
# A .cmd is read by cmd.exe, so its lines are CRLF whatever this file uses.
$cmdShim = @(
    '@echo off',
    'rem Records the call instead of registering a task.',
    ('>>"' + $script:log + '" echo schtasks %*'),
    'exit /b 0'
) -join "`r`n"
Set-Content -LiteralPath (Join-Path $script:fake 'schtasks.cmd') -Value ($cmdShim + "`r`n") -NoNewline
if (-not $onWindows) { & chmod 755 (Join-Path $script:fake 'schtasks') }

# Whether this platform keeps a user PATH value at all: .NET answers an empty string on a POSIX host and
# ignores the write, so the PATH-entry checks there would compare against nothing. The probe's own write is
# undone at once, and the value the case list may change is restored in the `finally`.
$savedUserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not $savedUserPath) { $savedUserPath = $null }
$userPathWritable = $false
if ($onWindows) {
    $probe = Join-Path $base 'path-probe'
    try {
        [Environment]::SetEnvironmentVariable('Path', $probe, 'User')
        $userPathWritable = ((Get-UserPath) -eq $probe)
    } catch {
        $userPathWritable = $false
    }
    if ($userPathWritable) { [Environment]::SetEnvironmentVariable('Path', $savedUserPath, 'User') }
}
$pathSkip = ''
if (-not $userPathWritable) { $pathSkip = 'this host has no user PATH store, so the installer records nothing' }

Write-Output "# install.ps1 harness: $pwsh"
if ($onWindows) {
    Write-Output '# host: Windows - every case runs install.ps1 itself, unmodified.'
} else {
    Write-Output '# host: not Windows - the cases run a copy of install.ps1 with its single OS read replaced'
    Write-Output '# (New-HostStub); the platform-refusal case runs the unmodified install.ps1.'
}

try {
    # The subject: install.ps1 itself on Windows, a copy with its single OS read replaced anywhere else.
    # Building that copy inside this `try` means a drift in install.ps1 still leaves the temp tree clean.
    $script:subject = $installer
    if (-not $onWindows) {
        $script:subject = New-HostStub -Source $installer -Directory (Join-Path $base 'subject')
    }

    if (-not $onWindows) {
        # The two checks that make the copy honest: one line differs, and it is the platform read.
        $original = @(Get-Content -LiteralPath $installer)
        $copy = @(Get-Content -LiteralPath $script:subject)
        $different = 0
        $lineCount = [Math]::Max($original.Count, $copy.Count)
        for ($i = 0; $i -lt $lineCount; $i++) {
            $left = if ($i -lt $original.Count) { $original[$i] } else { '' }
            $right = if ($i -lt $copy.Count) { $copy[$i] } else { '' }
            if ($left -cne $right) { $different++ }
        }
        Expect 'host stub: the copy has install.ps1 line for line' { $original.Count -eq $copy.Count }
        Expect 'host stub: exactly one line differs' { $different -eq 1 }
        Expect 'host stub: that line is the platform read' {
            $joined = $copy -join "`n"
            (-not $joined.Contains('[System.Environment]::OSVersion.Platform')) -and
            $joined.Contains('[System.PlatformID]::Win32NT  # host stub: the only line this copy replaces')
        }
    }

    # 1. The documented install: a verified archive from the fixture into a directory that does not exist
    # yet, with the logon task registered and started. The fixture's SHA256SUMS names two platforms with the
    # foreign line first, so exiting 0 here is the exact-name lookup doing its work.
    New-Case '01-install'
    $archive = New-Archive
    Set-Sums (Get-Sha256 $archive)
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    Expect 'default install exits 0' { $script:rc -eq 0 }
    Expect 'the binary is installed in the requested -BinDir' { Test-Path -LiteralPath $script:case.Dest -PathType Leaf }
    Expect 'the installed file is the archive member, byte for byte' {
        (Get-Content -LiteralPath $script:case.Dest -Raw) -ceq $body
    }
    Expect 'registration carries the exact action and task' {
        Logged ('/Create /TN Sangkar /SC ONLOGON /TR "' + $script:case.Dest + '" daemon run /F')
    }
    Expect 'the task is started after it is registered' { Before '/Create' '/Run' }
    Expect 'the start call names the task' { Logged ('/Run /TN ' + $taskName) }
    Expect 'the marker records the task and its action' {
        $marker = @(Get-Content -LiteralPath $script:case.Marker)
        $marker.Count -eq 2 -and $marker[0] -ceq $taskName -and $marker[1] -ceq ('"' + $script:case.Dest + '" daemon run')
    }
    Expect 'the diagnostic names the destination and the version' { Has "installed $($script:case.Dest) (sangkar $version)" }
    Expect 'the directory is appended to the user PATH' { (Get-UserPath).Contains($script:case.Bin) } -Skip $pathSkip

    # 2. -DryRun: the plan and nothing else, naming each thing it would touch.
    New-Case '02-dry-run'
    $archive = New-Archive
    Set-Sums (Get-Sha256 $archive)
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin, '-DryRun')
    Expect 'dry-run exits 0' { $script:rc -eq 0 }
    Expect 'dry-run names the version' { Has "version: $version" }
    Expect 'dry-run names the archive' { Has "archive: $zipName" }
    Expect 'dry-run names the destination' { Has "dest: $($script:case.Dest)" }
    Expect 'dry-run names the task and its action' {
        Has ('task: register and start task Sangkar ("' + $script:case.Dest + '" daemon run) at logon')
    }
    Expect 'dry-run writes nothing, not even -BinDir' { -not (Test-Path -LiteralPath $script:case.Bin) }
    Expect 'dry-run records no schtasks call' { -not (Test-Path -LiteralPath $script:log) }

    # 3. A refused host, with the unmodified install.ps1 whatever the platform: nonzero, one plain line, and
    # nothing written. A Windows host answers through PROCESSOR_ARCHITECTURE; a POSIX host refuses on the OS
    # first and case 4 is then the arch half of the same gate.
    New-Case '03-platform'
    $archive = New-Archive
    Set-Sums (Get-Sha256 $archive)
    Run -Subject $installer -Arch 'ARM64' -Arguments @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    Expect 'a refused host exits nonzero' { $script:rc -ne 0 }
    Expect 'the refusal is one install.ps1 line' {
        $refusal = @(Out-Lines)
        $refusal.Count -eq 1 -and $refusal[0].StartsWith('install.ps1: ')
    }
    Expect 'the refusal names the supported platform' { Has 'this installer supports Windows x86_64 only' }
    Expect 'the refusal writes nothing' { -not (Test-Path -LiteralPath $script:case.Bin) }
    Expect 'the refusal records no schtasks call' { -not (Test-Path -LiteralPath $script:log) }

    # 4. The architecture half of that gate, which needs a subject that gets past the OS read. On a Windows
    # host case 3 is this case over the unmodified file; here it runs the stubbed copy.
    if (-not $onWindows) {
        New-Case '04-processor'
        $archive = New-Archive
        Set-Sums (Get-Sha256 $archive)
        Run -Arch 'ARM64' -Arguments @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
        Expect 'a 32-bit PROCESSOR_ARCHITECTURE exits nonzero' { $script:rc -ne 0 }
        Expect 'it is refused by architecture, not by the OS' { Has 'PROCESSOR_ARCHITECTURE says ARM64, not AMD64' }
        Expect 'the arch refusal writes nothing' { -not (Test-Path -LiteralPath $script:case.Bin) }
        Expect 'the arch refusal records no schtasks call' { -not (Test-Path -LiteralPath $script:log) }
    }

    # 5. A digest that does not match: nothing is written, not even into an -BinDir that already exists.
    New-Case '05-checksum'
    $archive = New-Archive
    Set-Sums ('f' * 64)
    New-Item -ItemType Directory -Force -Path $script:case.Bin | Out-Null
    Set-Content -LiteralPath (Join-Path $script:case.Bin 'keep.txt') -Value 'sentinel'
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    Expect 'a checksum mismatch exits nonzero' { $script:rc -ne 0 }
    Expect 'it says which archive and that nothing was installed' {
        (Has "checksum mismatch for ${zipName}") -and (Has 'nothing was installed')
    }
    Expect 'it leaves -BinDir untouched' {
        (Test-Path -LiteralPath (Join-Path $script:case.Bin 'keep.txt')) -and (-not (Test-Path -LiteralPath $script:case.Dest))
    }
    Expect 'it records no schtasks call' { -not (Test-Path -LiteralPath $script:log) }

    # 6. SHA256SUMS carries the right digest under the other platform's name: a lookup that matched on the
    # digest alone would install, and the installer refuses because the name is what identifies the line.
    New-Case '06-missing-line'
    $archive = New-Archive
    $digest = Get-Sha256 $archive
    Set-Content -LiteralPath (Join-Path $script:case.Fixtures 'SHA256SUMS') -Value ("$digest  $linuxName")
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    Expect 'an archive with no line in SHA256SUMS exits nonzero' { $script:rc -ne 0 }
    Expect 'it names the line it needs' { Has "has no line for $zipName" }
    Expect 'it installs nothing' { -not (Test-Path -LiteralPath $script:case.Dest) }
    Expect 'it records no schtasks call' { -not (Test-Path -LiteralPath $script:log) }

    # 7. An archive shaped differently from one sangkar.exe at its root is refused before it is unpacked.
    New-Case '07-missing-member'
    $archive = New-Archive -Member 'README.md'
    Set-Sums (Get-Sha256 $archive)
    New-Item -ItemType Directory -Force -Path $script:case.Bin | Out-Null
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    Expect 'an archive without sangkar.exe exits nonzero' { $script:rc -ne 0 }
    Expect 'it lists what the archive holds instead' { Has 'must hold sangkar.exe at its root, not README.md' }
    Expect 'it installs nothing' { -not (Test-Path -LiteralPath $script:case.Dest) }
    Expect 'it records no schtasks call' { -not (Test-Path -LiteralPath $script:log) }

    # 8. -NoService: the binary and nothing else — no task, no marker, no schtasks call.
    New-Case '08-no-service'
    $archive = New-Archive
    Set-Sums (Get-Sha256 $archive)
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin, '-NoService')
    Expect '-NoService exits 0' { $script:rc -eq 0 }
    Expect '-NoService installs the binary' { Test-Path -LiteralPath $script:case.Dest -PathType Leaf }
    Expect '-NoService makes no schtasks call' { -not (Test-Path -LiteralPath $script:log) }
    Expect '-NoService records no task marker' { -not (Test-Path -LiteralPath $script:case.Marker) }

    # 9. -Uninstall: the task it registered, the binary it installed and the PATH entry it added go; the
    # data home under LOCALAPPDATA is the user's and stays.
    New-Case '09-uninstall'
    $archive = New-Archive
    Set-Sums (Get-Sha256 $archive)
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    Expect 'uninstall precondition: binary and task installed' {
        (Test-Path -LiteralPath $script:case.Dest) -and (Test-Path -LiteralPath $script:case.Marker)
    }
    New-Item -ItemType Directory -Force -Path $script:case.DaemonHome | Out-Null
    Set-Content -LiteralPath (Join-Path $script:case.DaemonHome 'sangkar.json') -Value '{}'
    Run @('-BinDir', $script:case.Bin, '-Uninstall')
    Expect 'uninstall exits 0' { $script:rc -eq 0 }
    Expect 'uninstall deletes its own task' { Logged ('/Delete /TN ' + $taskName + ' /F') }
    Expect 'uninstall registers nothing' { -not (Logged '/Create') }
    Expect 'uninstall removes the binary' { -not (Test-Path -LiteralPath $script:case.Dest) }
    Expect 'uninstall removes the task marker' { -not (Test-Path -LiteralPath $script:case.Marker) }
    Expect 'uninstall keeps the data home' { Test-Path -LiteralPath (Join-Path $script:case.DaemonHome 'sangkar.json') }
    Expect 'uninstall reports the PATH entry as removed' { Has "removed $($script:case.Bin) from the user PATH" } -Skip $pathSkip
    Expect 'uninstall removes the PATH entry itself' { -not (Get-UserPath).Contains($script:case.Bin) } -Skip $pathSkip

    # 10. -Uninstall after another installer wrote the marker: the action line is what decides ownership, so
    # the task is left alone and only the binary goes. install.sh's "matching ExecStart" rule, one level down.
    New-Case '10-uninstall-foreign'
    $archive = New-Archive
    Set-Sums (Get-Sha256 $archive)
    Run @('-FromFixture', $script:case.Fixtures, '-BinDir', $script:case.Bin)
    $foreignAction = '"C:\elsewhere\sangkar.exe" daemon run'
    Set-Content -LiteralPath $script:case.Marker -Value @($taskName, $foreignAction) -Encoding Unicode
    Run @('-BinDir', $script:case.Bin, '-Uninstall')
    Expect 'a foreign marker: uninstall still exits 0' { $script:rc -eq 0 }
    Expect 'a foreign marker: no /Delete call' { -not (Logged '/Delete') }
    Expect 'a foreign marker: the marker is left in place' { Test-Path -LiteralPath $script:case.Marker }
    Expect 'a foreign marker: the binary is still removed' { -not (Test-Path -LiteralPath $script:case.Dest) }
} finally {
    # The one piece of host state a case can change: install.ps1 appends the temp -BinDir to the user PATH
    # and -Uninstall removes it again. Put back what was there. Windows stores the value expanded, so a
    # restored entry that was written as %VARIABLE% comes back as text and resolves the same.
    if ($userPathWritable) {
        [Environment]::SetEnvironmentVariable('Path', $savedUserPath, 'User')
    }
    Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Output ('{0} of {1} checks failed' -f $script:fails, $script:checks)
if ($script:fails -gt 0) { exit 1 }
exit 0
