#!/usr/bin/env pwsh
# Install the verified Sangkar release binary and, by default, its logon task.
#
#   irm https://raw.githubusercontent.com/Alfar-Lab/sangkar-mcp/main/install.ps1 | iex
#
# Test hooks, not part of the interface: -FromFixture reads the archive and SHA256SUMS from a local
# directory instead of the network, and names the version, so no release list is fetched.
# SANGKAR_API_URL replaces the release list URL and SANGKAR_DOWNLOAD_BASE replaces the
# ".../releases/download/v<version>" prefix; each is joined with the same version and file names the
# default is, so a local fixture can serve a fake release.
[CmdletBinding()]
param(
    [string] $Version = '',
    [string] $BinDir = '',
    [switch] $NoService,
    [switch] $DryRun,
    [switch] $Uninstall,
    [switch] $Help,
    [string] $FromFixture = ''
)

$ErrorActionPreference = 'Stop'

$api_url_default = 'https://api.github.com/repos/Alfar-Lab/sangkar-mcp/releases?per_page=1'
$download_base_default = 'https://github.com/Alfar-Lab/sangkar-mcp/releases/download'
$archive_arch = 'x86_64-pc-windows-msvc'
$task_name = 'Sangkar'
$task_marker = '.sangkar-install-task'
$supported = 'this installer supports Windows x86_64 only'
# A running daemon holds sangkar.exe open, so the replacement waits as long as `daemon stop` does.
$stop_wait_ms = 5000
$service = -not $NoService

function Show-Usage {
    Write-Output @'
usage: install.ps1 [options]

  -Version V      release to install, with or without the leading v (default: the newest)
  -BinDir DIR     directory for the binary (default: %LOCALAPPDATA%\Programs\sangkar\bin)
  -NoService      install only the binary; leave any existing logon task unchanged
  -Uninstall      remove the matching installer-managed logon task, binary and PATH entry
  -DryRun         print the plan without changing anything
  -Help           this text

Only one platform is built: Windows x86_64.
The logon task runs as you, at your logon, and needs no elevation.
'@
}

# Progress and diagnostics are one plain line each, as install.sh writes them, and both stay in the
# success stream so a caller that captures the run with `*>` or `2>&1` reads them in order.
function Say { param([string] $Message) Write-Output $Message }
function Warn { param([string] $Message) Write-Output "install.ps1: $Message" }
function Die {
    param([string] $Message)
    Warn $Message
    exit 1
}

function Assert-Platform {
    # Checked before any network call and before anything is written, so a wrong host sees one line
    # and an exit status. PROCESSOR_ARCHITECTURE is the value Windows itself reports, read through
    # the environment so a fake one can state a 32-bit machine.
    $os = [System.Environment]::OSVersion.Platform
    if ($os -ne [System.PlatformID]::Win32NT) {
        Die "the operating system reports $os, not Windows; $supported"
    }
    $arch = $env:PROCESSOR_ARCHITECTURE
    if (-not $arch) { $arch = '(unset)' }
    if ($arch -ne 'AMD64') {
        Die "PROCESSOR_ARCHITECTURE says $arch, not AMD64; $supported"
    }
}

function Set-LegacyTls {
    # Windows PowerShell 5.1 still defaults to TLS 1.0 on some builds, and the release host answers
    # 1.0 with a handshake failure. PowerShell 7 negotiates its own protocols and is left alone.
    if ($PSVersionTable.PSVersion.Major -ge 6) { return }
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {
        Warn "TLS 1.2 cannot be selected: $($_.Exception.Message)"
    }
}

function Trim-DirectorySeparator {
    # A trailing separator would break both the PATH comparison and the line printed for it. A drive
    # root keeps its separator: C:\ is a directory, C: is a drive-relative location.
    param([string] $Path)
    while ($Path.Length -gt 1 -and ($Path.EndsWith('\') -or $Path.EndsWith('/'))) {
        $trimmed = $Path.Substring(0, $Path.Length - 1)
        if ($trimmed.Length -eq 2 -and $trimmed[1] -eq ':') { break }
        $Path = $trimmed
    }
    return $Path
}

function Get-FullPath {
    # The same answer install.sh's `absolute` gives: a relative argument resolves against the working
    # directory, and a leading ~ resolves the way the provider resolves it.
    param([string] $Path)
    if (-not $Path) { return '' }
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
}

function Test-OnPath {
    param([string] $Directory)
    $wanted = Trim-DirectorySeparator $Directory
    foreach ($entry in [string[]] ($env:Path -split ';')) {
        if (-not $entry) { continue }
        if ((Trim-DirectorySeparator $entry) -ieq $wanted) { return $true }
    }
    return $false
}

function Add-UserPath {
    # The user PATH value is the one registry write this installer makes; no elevation is asked for
    # and nothing machine-wide is touched. .NET reads the value expanded, so an entry another
    # installer stored as %VARIABLE% comes back as text.
    param([string] $Directory)
    $current = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = @()
    if ($current) { $entries = @($current -split ';' | Where-Object { $_ -ne '' }) }
    foreach ($entry in $entries) {
        if ((Trim-DirectorySeparator $entry) -ieq $Directory) { return $false }
    }
    [Environment]::SetEnvironmentVariable('Path', (@($entries) + $Directory) -join ';', 'User')
    return $true
}

function Remove-UserPath {
    param([string] $Directory)
    $current = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $current) { return $false }
    $kept = @()
    $found = $false
    foreach ($entry in @($current -split ';' | Where-Object { $_ -ne '' })) {
        if ((Trim-DirectorySeparator $entry) -ieq $Directory) {
            $found = $true
        } else {
            $kept += $entry
        }
    }
    if (-not $found) { return $false }
    if ($DryRun) { return $true }
    if ($kept.Count -eq 0) {
        [Environment]::SetEnvironmentVariable('Path', $null, 'User')
    } else {
        [Environment]::SetEnvironmentVariable('Path', ($kept -join ';'), 'User')
    }
    return $true
}

function Get-MachineHome {
    # The daemon's own rule, so the pid file the replacement waits on is the one the daemon writes:
    # SANGKAR_HOME when set, else %LOCALAPPDATA%\sangkar. An empty answer only skips the wait.
    $value = $env:SANGKAR_HOME
    if ($value) {
        if ($env:USERPROFILE -and ($value.StartsWith('~\') -or $value.StartsWith('~/'))) {
            $value = Join-Path $env:USERPROFILE $value.Substring(2)
        }
        return Trim-DirectorySeparator (Get-FullPath $value)
    }
    if ($env:LOCALAPPDATA) { return Trim-DirectorySeparator (Join-Path $env:LOCALAPPDATA 'sangkar') }
    if ($env:USERPROFILE) { return Trim-DirectorySeparator (Join-Path $env:USERPROFILE '.config\sangkar') }
    return ''
}

function Get-ChecksumFor {
    # The digest of the line whose file name is exactly $Name, or nothing. The file belongs to the
    # whole release, so a line for the other platform must be skipped rather than compared: the same
    # rule install.sh's checksum_for applies, and the reason Get-FileHash is not used as a checker.
    param([string] $SumsFile, [string] $Name)
    foreach ($line in @(Get-Content -LiteralPath $SumsFile)) {
        if ($line -match '^([0-9a-fA-F]{64})  (.*)$') {
            if ($Matches[2] -ceq $Name) { return $Matches[1] }
        }
    }
    return ''
}

function Get-ArchiveNames {
    # Every entry the archive holds, read from its index so an archive shaped differently than one
    # sangkar.exe at the root is refused before anything is unpacked. Windows PowerShell 5.1 needs
    # the assembly loaded; PowerShell 7 already has the type.
    param([string] $Archive)
    if (-not ('System.IO.Compression.ZipFile' -as [type])) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
    }
    $zip = [System.IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        foreach ($entry in $zip.Entries) { Write-Output $entry.FullName }
    } finally {
        $zip.Dispose()
    }
}

function Get-Artifact {
    # One seam for both sources: the network is the documented path, a fixture directory is the test
    # hook. -FromFixture names the version, so neither branch asks the release list.
    param([string] $Source, [string] $Destination)
    if ($fixture) {
        Copy-Item -LiteralPath $Source -Destination $Destination -Force
    } else {
        Invoke-WebRequest -Uri $Source -OutFile $Destination -UseBasicParsing
    }
}

function Invoke-Schtasks {
    # schtasks is called unqualified, like systemctl in install.sh, so a shim first on PATH is the one
    # that runs. A missing utility is reported as a failed call rather than a thrown error.
    param([string[]] $Arguments)
    try {
        $text = (& schtasks @Arguments 2>&1 | Out-String).Trim()
        $code = $LASTEXITCODE
    } catch {
        return [pscustomobject]@{ Code = -1; Text = $_.Exception.Message }
    }
    return [pscustomobject]@{ Code = $code; Text = $text }
}

function Stop-InstalledDaemon {
    # Windows locks a running executable, so the daemon is asked to leave before its binary is
    # touched: the analogue of the systemd takeover, and the reason a stale pid file is waited on
    # rather than assumed. A binary that cannot answer is treated as not running.
    param([string] $Executable, [string] $MachineHome)
    if (-not (Test-Path -LiteralPath $Executable -PathType Leaf)) { return }
    $running = $false
    try {
        & $Executable daemon status *> $null
        $running = ($LASTEXITCODE -eq 0)
    } catch {
        $running = $false
    }
    if (-not $running) { return }
    Say 'stopping the running daemon'
    # A refused stop request is not fatal on its own: the pid file that is still there after the wait
    # is what makes the replacement fail, and that failure names the daemon.
    try { & $Executable daemon stop *> $null } catch { }
    if (-not $MachineHome) { return }
    $pid_path = Join-Path $MachineHome 'daemon.pid'
    $deadline = [DateTime]::UtcNow.AddMilliseconds($stop_wait_ms)
    while ((Test-Path -LiteralPath $pid_path) -and ([DateTime]::UtcNow -lt $deadline)) {
        Start-Sleep -Milliseconds 100
    }
}

function Test-ManagedTask {
    # The marker names the task and the exact action this installer registers, so -Uninstall touches
    # only its own task: the analogue of matching "ExecStart=... daemon run" in the unit file.
    param([string] $MarkerPath, [string] $Executable)
    if (-not (Test-Path -LiteralPath $MarkerPath -PathType Leaf)) { return $false }
    $lines = @(Get-Content -LiteralPath $MarkerPath)
    if ($lines.Count -lt 2) { return $false }
    return (($lines[0] -ceq $task_name) -and ($lines[1] -ceq ('"' + $Executable + '" daemon run')))
}

function Register-LogonTask {
    # schtasks.exe and not Register-ScheduledTask: the utility has no parallel-run and no module
    # surface, and a shim on PATH can observe the registration without performing it. The task runs
    # at logon as the invoking user, so nothing is escalated and no service is installed. The answer
    # is the list of things that went wrong, so the caller decides what a partial install is.
    param([string] $Executable, [string] $MarkerPath)
    $problems = @()
    $task_action = '"' + $Executable + '" daemon run'
    $created = Invoke-Schtasks @('/Create', '/TN', $task_name, '/SC', 'ONLOGON', '/TR', $task_action, '/F')
    if ($created.Code -ne 0) {
        return @("cannot register task ${task_name}: $($created.Text)")
    }
    try {
        Set-Content -LiteralPath $MarkerPath -Value @($task_name, $task_action) -Encoding Unicode
    } catch {
        $problems += "cannot record the task in $MarkerPath; -Uninstall will leave task $task_name in place"
    }
    $started = Invoke-Schtasks @('/Run', '/TN', $task_name)
    if ($started.Code -ne 0) {
        $problems += "task $task_name is registered but did not start: $($started.Text)"
        $problems += "start it with: schtasks /Run /TN $task_name"
    }
    return $problems
}

function Remove-LogonTask {
    param([string] $MarkerPath, [string] $Executable)
    if (-not (Test-ManagedTask -MarkerPath $MarkerPath -Executable $Executable)) { return }
    if ($DryRun) {
        Say "would delete task $task_name"
        return
    }
    $deleted = Invoke-Schtasks @('/Delete', '/TN', $task_name, '/F')
    if ($deleted.Code -ne 0) {
        Die "cannot delete task ${task_name}: $($deleted.Text); task and binary kept. Run: schtasks /Delete /TN $task_name /F"
    }
    Say "deleted task $task_name"
    try {
        Remove-Item -LiteralPath $MarkerPath -Force
    } catch {
        Warn "cannot remove $MarkerPath"
    }
}

if ($Help) {
    Show-Usage
    exit 0
}

Assert-Platform

if (-not $BinDir) {
    if (-not $env:LOCALAPPDATA) { Die 'LOCALAPPDATA is not set' }
    $BinDir = Join-Path $env:LOCALAPPDATA 'Programs\sangkar\bin'
}
$bin = Trim-DirectorySeparator (Get-FullPath $BinDir)
$dest = Join-Path $bin 'sangkar.exe'
$marker_path = Join-Path $bin $task_marker
$machine_home = Get-MachineHome

if ($Uninstall) {
    # Task, then binary, then the PATH entry. Settings, graphs and the data home stay: they are the
    # user's state, not the installer's.
    Remove-LogonTask -MarkerPath $marker_path -Executable $dest
    if (Test-Path -LiteralPath $dest -PathType Leaf) {
        if ($DryRun) {
            Say "would remove $dest"
        } else {
            Stop-InstalledDaemon -Executable $dest -MachineHome $machine_home
            try {
                Remove-Item -LiteralPath $dest -Force
            } catch {
                Die "cannot remove $dest"
            }
            Say "removed $dest"
        }
    } else {
        Say "install.ps1: nothing at $dest"
    }
    if (Remove-UserPath -Directory $bin) {
        if ($DryRun) {
            Say "would remove $bin from the user PATH"
        } else {
            Say "removed $bin from the user PATH"
        }
    }
    exit 0
}

$version = $Version.Trim()
if ($version.StartsWith('v')) { $version = $version.Substring(1) }
$fixture = Get-FullPath $FromFixture
if ($fixture -and -not (Test-Path -LiteralPath $fixture -PathType Container)) {
    Die "no fixture directory at $fixture"
}
if ($fixture -and -not $version) {
    $candidates = @(Get-ChildItem -LiteralPath $fixture -Filter "sangkar-*-$archive_arch.zip" -File | Sort-Object Name)
    if ($candidates.Count -eq 0) { Die "no sangkar-*-$archive_arch.zip in $fixture" }
    if ($candidates.Count -gt 1) { Die "$($candidates.Count) sangkar-*-$archive_arch.zip files in $fixture; pass -Version" }
    $name = $candidates[0].Name
    $version = $name.Substring('sangkar-'.Length, $name.Length - 'sangkar-'.Length - "-$archive_arch.zip".Length)
    if (-not $version) { Die "the fixture archive $name has an empty version" }
}

if (-not $version) {
    Set-LegacyTls
    $api_url = $api_url_default
    if ($env:SANGKAR_API_URL) { $api_url = $env:SANGKAR_API_URL }
    # The list endpoint, never releases/latest: a release marked pre-release is skipped by latest,
    # and every release so far is a pre-release. One entry is the newest by publish time.
    try {
        $releases = (Invoke-WebRequest -Uri $api_url -UseBasicParsing).Content
    } catch {
        Die "cannot read the release list from $api_url (HTTP error or no network); pick one with -Version"
    }
    if (-not $releases -or ($releases -replace '\s', '') -eq '[]') {
        Die "the release list at $api_url is empty; there is nothing to install"
    }
    $tag = ''
    try {
        $entries = @($releases | ConvertFrom-Json)
        if ($entries.Count -gt 0) { $tag = [string] $entries[0].tag_name }
    } catch {
        $tag = ''
    }
    if (-not $tag) { Die "no tag_name in the release list from $api_url; pick one with -Version" }
    $version = $tag
    if ($version.StartsWith('v')) { $version = $version.Substring(1) }
    if (-not $version) { Die "the newest release has an empty tag; pick one with -Version" }
}

$archive_name = "sangkar-$version-$archive_arch.zip"
$download_base = "$download_base_default/v$version"
if ($env:SANGKAR_DOWNLOAD_BASE) { $download_base = $env:SANGKAR_DOWNLOAD_BASE }
$action = '"' + $dest + '" daemon run'
if ($fixture) {
    $archive_source = Join-Path $fixture $archive_name
    $sums_source = Join-Path $fixture 'SHA256SUMS'
} else {
    $archive_source = "$download_base/$archive_name"
    $sums_source = "$download_base/SHA256SUMS"
}

if ($DryRun) {
    Say "version: $version"
    Say "archive: $archive_name"
    Say "url: $archive_source"
    Say "dest: $dest"
    if ($service) {
        Say "task: register and start task $task_name ($action) at logon"
    } else {
        Say 'task: unchanged'
    }
    if (Test-OnPath -Directory $bin) {
        Say "path: $bin is on PATH"
    } else {
        Say "path: add $bin to the user PATH"
    }
    exit 0
}

if (-not $fixture) { Set-LegacyTls }
$work = Join-Path ([System.IO.Path]::GetTempPath()) ('sangkar-install-' + [Guid]::NewGuid().ToString('N'))
try {
    try {
        New-Item -ItemType Directory -Path $work | Out-Null
    } catch {
        Die 'cannot create a temporary directory'
    }
    $archive_path = Join-Path $work $archive_name
    $sums_path = Join-Path $work 'SHA256SUMS'
    try { Get-Artifact -Source $archive_source -Destination $archive_path } catch { Die "cannot get $archive_source; nothing was installed" }
    try { Get-Artifact -Source $sums_source -Destination $sums_path } catch { Die "cannot get $sums_source; nothing was installed" }

    $expected = Get-ChecksumFor -SumsFile $sums_path -Name $archive_name
    if (-not $expected) { Die "SHA256SUMS from $sums_source has no line for $archive_name; nothing was installed" }
    try {
        $actual = (Get-FileHash -LiteralPath $archive_path -Algorithm SHA256).Hash
    } catch {
        Die "cannot hash $archive_path; nothing was installed"
    }
    if ($expected -ine $actual) {
        Die "checksum mismatch for ${archive_name}: SHA256SUMS says $expected, the download is $actual; nothing was installed"
    }

    try {
        $names = @(Get-ArchiveNames -Archive $archive_path)
    } catch {
        Die "cannot read $archive_name as a zip archive; nothing was installed"
    }
    if ($names.Count -ne 1 -or $names[0] -cne 'sangkar.exe') {
        $listing = 'no entries'
        if ($names.Count -gt 0) { $listing = $names -join ', ' }
        Die "$archive_name must hold sangkar.exe at its root, not $listing; nothing was installed"
    }
    $stage = Join-Path $work 'stage'
    try {
        Expand-Archive -LiteralPath $archive_path -DestinationPath $stage -Force
    } catch {
        Die "cannot extract sangkar.exe from $archive_name; nothing was installed"
    }
    $extracted = Join-Path $stage 'sangkar.exe'
    if (-not (Test-Path -LiteralPath $extracted -PathType Leaf)) {
        Die "$archive_name did not expand to sangkar.exe at its root; nothing was installed"
    }
    try {
        New-Item -ItemType Directory -Force -Path $bin | Out-Null
    } catch {
        Die "cannot create $bin"
    }
    if (-not (Test-Path -LiteralPath $bin -PathType Container)) { Die "cannot create $bin" }
    Stop-InstalledDaemon -Executable $dest -MachineHome $machine_home
    try {
        Copy-Item -LiteralPath $extracted -Destination $dest -Force
    } catch {
        Die "cannot install ${dest}; the daemon may still hold it. Run 'sangkar daemon stop' and rerun"
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

Say "installed $dest (sangkar $version)"
if ($service) {
    $problems = @(Register-LogonTask -Executable $dest -MarkerPath $marker_path)
    foreach ($problem in $problems) { Warn $problem }
    if ($problems.Count -gt 0) {
        Die 'task setup incomplete; the binary can still be used directly'
    }
    Say "registered and started task $task_name; it runs daemon run at your logon"
}
Say "next: run 'sangkar index' in a repository to build its graph, or 'sangkar status' to see what"
Say 'is indexed already.'

if (-not (Test-OnPath -Directory $bin)) {
    if (Add-UserPath -Directory $bin) {
        Say "added $bin to the user PATH"
    } else {
        Say "$bin is already in the user PATH"
    }
    Say 'this session does not see it yet; open a new terminal, or run:'
    Say ('$env:Path = "' + $bin + ';$env:Path"')
}
