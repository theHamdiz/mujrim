# Installs Mujrim on Windows for you alone: no administrator, nothing else needed. Run it again for
# the newest release. Paste this into PowerShell:
#
#   irm https://mujrim.cc/install.ps1 | iex
#
# With options:
#
#   & ([scriptblock]::Create((irm https://mujrim.cc/install.ps1))) -Uninstall
#
#   -Version 1.2.0   installs that release
#   -Dir FOLDER      puts it somewhere else
#   -Engines NAMES   downloads the newest engines of other authors as well: all, none, or names such
#                    as stockfish,reckless. Without it you choose from a list.
#   -EngineOnly      installs the engine Ateed and nothing else: one file in the folder Mujrim-Ateed of
#                    your programs, or in the FOLDER of -Dir. No app, no menu entry, no questions.
#   -Uninstall       takes it off again, and asks about your games and settings
#   -All             with -Uninstall: deletes them as well, without a question
#   -Keep            with -Uninstall: keeps them, without a question
param(
    [string]$Version,
    [string]$Dir,
    [string[]]$Engines,
    [switch]$EngineOnly,
    [switch]$Uninstall,
    [switch]$All,
    [switch]$Keep
)

# A function, so that a download of this script that stopped does nothing, and so that nothing of it
# stays behind in the PowerShell of the person.
function Install-Mujrim {
    param([string]$Version, [string]$Dir, [string]$Engines, [bool]$EngineOnly, [bool]$Uninstall,
        [bool]$All, [bool]$Keep)

    $ErrorActionPreference = 'Stop'
    # The bar of Windows PowerShell makes downloads many times slower.
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $releases = $env:MUJRIM_RELEASES
    if (-not $releases) { $releases = 'https://github.com/theHamdiz/mujrim/releases' }
    $folder = $Dir
    if (-not $folder) { $folder = $env:MUJRIM_DIR }
    if (-not $folder) {
        $name = if ($EngineOnly) { 'Programs\Mujrim-Ateed' } else { 'Programs\Mujrim' }
        $folder = Join-Path $env:LOCALAPPDATA $name
    }
    $folder = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($folder)

    # The updater is a program of the window kind, for which PowerShell neither waits nor shows
    # what it says.
    function Invoke-Updater([string]$Program, [string]$Arguments, [switch]$Return) {
        $start = New-Object Diagnostics.ProcessStartInfo $Program, $Arguments
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        $running = [Diagnostics.Process]::Start($start)
        $problems = $running.StandardError.ReadToEndAsync()
        while ($null -ne ($line = $running.StandardOutput.ReadLine())) {
            if ($Return) { $line } else { Write-Host $line }
        }
        $running.WaitForExit()
        $problem = $problems.Result.Trim()
        if ($running.ExitCode -ne 0) { throw $problem }
        if ($problem) { Write-Warning $problem }
    }

    if (($All -or $Keep) -and -not $Uninstall) { throw '-All and -Keep go with -Uninstall.' }
    if ($Engines -and $Uninstall) { throw '-Engines does not go with -Uninstall.' }
    if ($EngineOnly -and ($Engines -or $All -or $Keep)) {
        throw '-EngineOnly goes with -Version, -Dir and -Uninstall.'
    }
    $engine = Join-Path $folder 'mujrim-ateed.exe'
    $isInstalled = Test-Path -LiteralPath (Join-Path $folder '.installed')
    if ($EngineOnly -and $isInstalled) {
        throw "$engine belongs to an installed Mujrim. Name another folder with -Dir."
    }
    if ($EngineOnly -and $Uninstall) {
        if (-not (Test-Path -LiteralPath $engine)) { throw "There is no $engine" }
        Remove-Item -LiteralPath $engine
        Write-Host "Removed $engine"
        return
    }
    if ($Uninstall) {
        $updater = Join-Path $folder 'mujrim-updater.exe'
        if (-not (Test-Path -LiteralPath $updater)) { throw "Mujrim is not in $folder" }
        $arguments = "uninstall --dir `"$folder`""
        if ($All) { $arguments += ' --all' } elseif ($Keep) { $arguments += ' --keep' }
        Invoke-Updater $updater $arguments
        return
    }

    # Files of anything else could have the names of ours, and would be replaced now and deleted
    # later. The updater looks again, but by then the release was downloaded.
    $isUnpacked = (Test-Path -LiteralPath (Join-Path $folder 'mujrim-updater.exe')) -and
        (Test-Path -LiteralPath (Join-Path $folder 'nnue'))
    if (-not $EngineOnly -and -not $isInstalled -and -not $isUnpacked -and
        (Test-Path -LiteralPath $folder)) {
        # Downloads that an earlier one left behind, and what systems add to every folder.
        $known = 'engines', 'nnue', 'syzygy', '.arriving', '.DS_Store', 'desktop.ini'
        $other = Get-ChildItem -LiteralPath $folder -Force |
            Where-Object { $known -notcontains $_.Name } | Select-Object -First 1
        if ($other) {
            throw "$folder is not a folder of Mujrim and has other files in it, such as " +
                "$($other.Name). Name a new or an empty one with -Dir."
        }
    }

    # PowerShell for Intel runs on ARM as well, and says what it is itself.
    $processor = "$env:PROCESSOR_ARCHITEW6432 $env:PROCESSOR_ARCHITECTURE $env:PROCESSOR_IDENTIFIER"
    $target = if ($processor -match 'ARM') { 'aarch64-pc-windows-msvc' }
    elseif ($processor -match 'AMD64') { 'x86_64-pc-windows-msvc' }
    else { 'i686-pc-windows-gnu' }

    $from = if ($Version) { "$releases/download/v$($Version -replace '^v')" }
    else { "$releases/latest/download" }

    # Windows brings curl, which continues what an earlier run left behind.
    function Get-Part([string]$Address, [string]$Path) {
        $curl = Get-Command curl.exe -CommandType Application -ErrorAction SilentlyContinue
        if ($curl) {
            & $curl[0].Source -fL --retry 3 --progress-bar -C - -o $Path $Address
            if ($LASTEXITCODE -ne 0) { throw "$Address did not arrive. Run this again to continue." }
        }
        else { Invoke-WebRequest -UseBasicParsing -Uri $Address -OutFile $Path }
    }

    # Beside the place it goes to, so that the files only have to be moved there.
    # A mark in it says that it is ours, so that a folder of somebody else is never touched.
    $work = "$folder.download"
    $mark = '.mujrim-download'
    if ((Test-Path -LiteralPath $work) -and
        -not (Test-Path -LiteralPath (Join-Path $work $mark)) -and
        (Get-ChildItem -LiteralPath $work -Force | Select-Object -First 1)) {
        throw "$work is in the way: the download would go there. Rename it, or name another folder with -Dir."
    }
    $null = New-Item -ItemType Directory -Force -Path $work
    $null = New-Item -ItemType File -Force -Path (Join-Path $work $mark)
    Write-Host "Looking for the release for $target"
    $list = Join-Path $work 'sums'
    if (Test-Path -LiteralPath $list) { Remove-Item -LiteralPath $list }
    try { Get-Part "$from/SHA256SUMS.txt" $list }
    catch {
        # What has arrived of a release stays, to continue it.
        if (-not (Get-ChildItem -LiteralPath $work -Force | Where-Object { $_.Name -ne $mark })) {
            Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
        }
        throw "No release was found at $releases. Either there is none yet, or the network is down."
    }
    $product = if ($EngineOnly) { 'mujrim-ateed' } else { 'mujrim' }
    $pattern = "^(?<sum>[0-9a-f]{64}) [ *](?<file>$product-v\S*-$([regex]::Escape($target))\.zip)$"
    $found = Get-Content -LiteralPath $list | Where-Object { $_ -match $pattern } |
        Select-Object -First 1
    Remove-Item -LiteralPath $list
    if (-not $found) { throw "This release has no build for $target." }
    $null = $found -match $pattern
    $expected, $file = $Matches.sum, $Matches.file

    # Named by its checksum: what is left of another release is never continued.
    $archive = Join-Path $work "$expected.zip"
    $isWhole = {
        (Test-Path -LiteralPath $archive) -and
        (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -eq $expected
    }
    if (-not (& $isWhole)) {
        Write-Host "Downloading $file"
        Get-Part "$from/$file" $archive
    }
    if (-not (& $isWhole)) {
        Remove-Item -LiteralPath $archive
        throw "$file does not match its checksum, so nothing was installed. Please try again."
    }

    $unpacked = Join-Path $work 'unpacked'
    if (Test-Path -LiteralPath $unpacked) { Remove-Item -LiteralPath $unpacked -Recurse -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $unpacked)
    $package = Join-Path $unpacked ([IO.Path]::GetFileNameWithoutExtension($file))

    # The engine for a chess program that is here already. The archive has a build for each kind of
    # processor, and only the one that suits this computer stays.
    if ($EngineOnly) {
        $best = & (Join-Path $package 'mujrim-ateed.exe') build
        if (-not $best -or -not (Test-Path -LiteralPath $best)) {
            throw "$file does not run on this computer."
        }
        $null = New-Item -ItemType Directory -Force -Path $folder
        Move-Item -LiteralPath $best -Destination $engine -Force
        Remove-Item -LiteralPath $work -Recurse -Force
        Write-Host 'Mujrim Ateed is installed. Add this file to your chess program as a UCI engine:'
        Write-Host "  $engine"
        return
    }

    $updater = Join-Path $package 'mujrim-updater.exe'
    if (-not (Test-Path -LiteralPath $updater)) { throw "$file is not a package of Mujrim." }

    Invoke-Updater $updater "install `"$package`" --dir `"$folder`""
    Remove-Item -LiteralPath $work -Recurse -Force

    # Engines of other authors: those that were named, or those the person chooses. Where nobody can
    # answer, nothing is downloaded.
    $updater = Join-Path $folder 'mujrim-updater.exe'
    if (-not $Engines -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
        $list = @(Invoke-Updater $updater 'engines' -Return)
        if ($list) {
            Write-Host "`nMujrim brings its own engines. Would you like others as well?`n"
            $list | ForEach-Object { Write-Host $_ }
            try { $Engines = Read-Host "`nNumbers or names, 'all', or Enter for none" }
            catch { $Engines = '' }
        }
    }
    $wanted = ($Engines -replace '[^\w, ]').Trim()
    if ($wanted -and $wanted -ne 'none') {
        try { Invoke-Updater $updater "engines `"$wanted`"" }
        catch { throw "Mujrim is installed, but not every engine is. $_" }
    }
    if (Test-Path -LiteralPath (Join-Path $folder 'mujrim-hub.exe')) {
        Write-Host 'You find Mujrim Hub in the Start menu.'
    }
    else { Write-Host 'There is no app for this system. The engines work in any chess program.' }
}

# In braces, because a line that is cut short would still be a command, with options missing.
& { Install-Mujrim $Version $Dir ($Engines -join ',') $EngineOnly $Uninstall $All $Keep }
