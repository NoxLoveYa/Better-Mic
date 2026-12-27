<#
.SYNOPSIS
Installs, updates and removes Better Mic for real, under the name "Better Mic Test" and with folders of its own, so an
installed Better Mic, its presets and its start with Windows stay as they are. Run build.ps1 first.

It shows the window of the app for a moment, in trial mode, and needs a signed-in desktop.
#>
param([string]$Blood = 'blood')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$root = (Resolve-Path "$PSScriptRoot\..").Path
# Not TEMP itself: it may have a short name such as USER~1, which the target of a shortcut never has.
$temp = "$([Environment]::GetFolderPath('LocalApplicationData'))\Temp\better-mic-setup-test-$PID"
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$menu = [Environment]::GetFolderPath('Programs')
New-Item -ItemType Directory -Force "$temp\data\presets", "$temp\trial" | Out-Null
$script:bad = 0
function Check([string]$What, [bool]$Is) {
    Write-Host ("{0} {1}" -f $(if ($Is) { 'ok  ' } else { $script:bad++; 'FAIL' }), $What)
}
function Entry([string]$Name) { (Get-Item $run).GetValue($Name) }

# The same script, for another name.
$app = [IO.File]::ReadAllText("$PSScriptRoot\app.iss")
$app = $app -replace '#define AppName ".*"', '#define AppName "Better Mic Test"' -replace '#define AppId ".*"', '#define AppId "NoxLoveYa.BetterMic.Test"'
$app = $app -replace '#define AppDir ".*"', "#define AppDir `"$temp\app`"" -replace '#define DataDir ".*"', "#define DataDir `"$temp\data`""
[IO.File]::WriteAllText("$PSScriptRoot\test-app.iss", $app)
function Build([string]$Version) {
    & "$root\out\kit\installer\build.ps1" -App "$PSScriptRoot\test-app.iss" -Script "$PSScriptRoot\setup.iss" -Stage "$root\out\stage" -Out "$temp\setup" -Version $Version -Blood $Blood | Out-Null
    (Get-ChildItem "$temp\setup\*$Version.exe").FullName
}
function Setup([string]$File, [string[]]$With) { (Start-Process $File $With -PassThru -Wait).ExitCode }

$home_before = $env:BETTER_MIC_HOME
$env:BETTER_MIC_HOME = "$temp\trial"
$users = Entry 'Better Mic'
$exe = "$temp\app\better-mic.exe"
try {
    $one = Build '1.0.0'
    $two = Build '1.0.1'
    Check 'it installs' ((Setup $one @('/SILENT')) -eq 0 -and (Test-Path $exe))
    Check 'with a shortcut in the Start menu, and none on the desktop' ((Test-Path "$menu\Better Mic Test.lnk") -and -not (Test-Path "$([Environment]::GetFolderPath('Desktop'))\Better Mic Test.lnk"))
    Check 'the licences are beside it' (Test-Path (Join-Path (Split-Path $exe) 'Licences.txt'))
    Check 'the program is the one that was built' ((Get-FileHash $exe).Hash -eq (Get-FileHash "$root\out\stage\better-mic.exe").Hash)
    $p = Start-Process $exe -PassThru
    Start-Sleep 4
    $p.Refresh()
    Check 'the installed program opens its window' (-not $p.HasExited -and $p.MainWindowHandle -ne 0)
    [IO.File]::WriteAllText("$temp\data\presets\mine.json", '[]')
    Check 'an update while it runs works' ((Setup $two @('/SILENT')) -eq 0)
    Check 'the running one ended by itself' ($p.WaitForExit(1000) -and $p.ExitCode -eq 0)
    $said = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -like 'Better Mic Test*' }
    Check 'Windows knows the new version' ($said.DisplayVersion -eq '1.0.1')
    Set-ItemProperty $run 'Better Mic Test' "`"$exe`" --autostarted"
    Check 'it is removed' ((Setup $two @('/SILENT', '/REMOVE')) -eq 0 -and -not (Test-Path $exe))
    Check 'and its start with Windows too' ($null -eq (Entry 'Better Mic Test'))
    Check 'the shortcut is gone' (-not (Test-Path "$menu\Better Mic Test.lnk"))
    Check 'the presets stay' (Test-Path "$temp\data\presets\mine.json")
    Set-ItemProperty $run 'Better Mic Test' '"C:\portable\better-mic.exe" --autostarted'
    $null = Setup $two @('/SILENT')
    Check 'removed with its data' ((Setup $two @('/SILENT', '/REMOVE', '/DELETEDATA')) -eq 0 -and -not (Test-Path "$temp\data"))
    Check 'the start of a portable copy stays' ((Entry 'Better Mic Test') -like '*portable*')
    Check 'the Better Mic of this PC was not touched' ((Entry 'Better Mic') -eq $users)
}
finally {
    $env:BETTER_MIC_HOME = $home_before
    Remove-ItemProperty $run 'Better Mic Test' -ErrorAction SilentlyContinue
    Remove-Item "$PSScriptRoot\test-app.iss" -ErrorAction SilentlyContinue
    Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue
}
if ($script:bad) { throw "$script:bad checks failed" }