<#
.SYNOPSIS
Better Mic with the real virtual cable, on a build machine: it installs two drivers of VB-Audio and moves the pointer,
so it is not for a computer somebody uses. It needs out\stage\better-mic.exe, out\live.exe and Python with numpy.

The app installs VB-Cable by its own button. The Hi-Fi Cable of VB-Audio stands in for a microphone: what is played on it
comes out of its other end, and the engine takes that end for its microphone.
#>
param([string]$Shots = 'out\shots\cable')
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This is for a build machine: it installs drivers.' }
Set-Location "$PSScriptRoot\..\.."
New-Item -ItemType Directory -Force $Shots, out\cable\home | Out-Null
$Shots = (Resolve-Path $Shots).Path
$script:bad = 0
function Check([string]$What, [bool]$Is) { Write-Host ("{0} {1}" -f $(if ($Is) { 'ok  ' } else { $script:bad++; 'FAIL' }), $What) }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
[ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPolicyConfig {
    void GetMixFormat([MarshalAs(UnmanagedType.LPWStr)] string id, out IntPtr format);
    void GetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, int first, out IntPtr format);
    void ResetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id);
    void SetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr end, IntPtr mix);
}
[ComImport, Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")] class PolicyConfig { }
public static class Formats {
    // Gives one end the format of the other, as its page in the sound settings does.
    public static void Same(string from, string to) {
        var p = (IPolicyConfig)new PolicyConfig(); IntPtr end, mix;
        p.GetDeviceFormat(from, 0, out end); p.GetMixFormat(from, out mix);
        p.SetDeviceFormat(to, end, mix);
    }
}
public static class M {
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
    public static void Click(int x, int y) { SetCursorPos(x, y); System.Threading.Thread.Sleep(150); mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(60); mouse_event(4, 0, 0, 0, UIntPtr.Zero); }
}
"@
function Snap([string]$Name) {
    $r = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $b = New-Object Drawing.Bitmap $r.Width, $r.Height
    $g = [Drawing.Graphics]::FromImage($b)
    $g.CopyFromScreen(0, 0, 0, 0, $b.Size)
    $b.Save("$Shots\$Name.png")
    $g.Dispose(); $b.Dispose()
}
$all = [Windows.Automation.Condition]::TrueCondition
function Tree([IntPtr]$Window) { [Windows.Automation.AutomationElement]::FromHandle($Window).FindAll('Descendants', $all) }
function Press([IntPtr]$Window, [string]$Name) {
    $e = Tree $Window | Where-Object { $_.Current.Name -like $Name } | Select-Object -First 1
    if (-not $e) { Write-Host "there is no $Name"; return $false }
    $r = $e.Current.BoundingRectangle
    [M]::Click([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
    Start-Sleep 1
    $true
}
function Devices { cmd /c "out\live.exe devices 2>&1" }

$root = [Windows.Automation.AutomationElement]::RootElement
# The window whose title is like this, or null.
function Find([string]$Title) { $root.FindAll('Children', $all) | Where-Object { $_.Current.Name -like $Title } | Select-Object -First 1 }
function Await([string]$Title, [int]$Seconds) {
    for ($i = 0; $i -lt $Seconds; $i++) { $w = Find $Title; if ($w) { return $w }; Start-Sleep 1 }
}
# Windows asks for each driver whether to trust its maker. Says yes to all of it for so long.
function Agree([int]$Seconds) {
    for ($i = 0; $i -lt $Seconds; $i++) {
        $w = Find 'Windows Security'
        if ($w) { Snap "driver-$i"; $null = Press ([IntPtr]$w.Current.NativeWindowHandle) 'Install' } else { Start-Sleep 1 }
    }
}

# A server has the sound of Windows turned off.
Start-Service AudioEndpointBuilder, Audiosrv
Write-Host 'before:'; Devices | Out-Host

# The app installs the cable: its button, then the installer of VB-Audio.
$env:BETTER_MIC_HOME = (Resolve-Path out\cable\home).Path
$app = Start-Process out\stage\better-mic.exe -PassThru
Start-Sleep 6
$app.Refresh()
Snap '1-app'
$window = $app.MainWindowHandle
Check 'the app offers the cable' (Press $window 'Install')
$setup = Await 'VB-Audio Virtual Cable Driver Installation*' 90
Check 'it fetches, checks and starts the installer of VB-Audio' ($null -ne $setup)
Start-Sleep 2
Snap '2-installer'
$h = [IntPtr]$setup.Current.NativeWindowHandle
Write-Host 'the installer shows:' ((Tree $h | ForEach-Object { "$($_.Current.ClassName) '$($_.Current.Name)'" }) -join ' | ')
if (-not (Press $h 'Install Driver*')) {
    # It draws the button itself.
    $r = $setup.Current.BoundingRectangle
    [M]::Click([int]($r.X + 730), [int]($r.Y + 376))
}
Agree 30
Snap '3-installed'
# It says that it is done, in a box to close.
$box = Find 'Information*'; if (-not $box) { $box = Find 'VB-*CABLE*' }
Write-Host 'windows:' (($root.FindAll('Children', $all) | ForEach-Object { $_.Current.Name }) -join ' | ')
Get-Process VBCABLE_Setup* -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep 5
Write-Host 'with the cable:'; $now = Devices; $now | Out-Host
Check 'Windows has both ends of the cable' ("$now" -match 'CABLE Input \(' -and "$now" -match 'CABLE Output \(')
Snap '4-after'
$names = (Tree $window | ForEach-Object { $_.Current.Name } | Where-Object { $_ }) -join ' | '
Write-Host "the app: $names"
Check 'the app found the cable without a restart' ($names -match 'CABLE Input')
Check 'and asks for none' ($names -notmatch 'not there yet')

# The stand-in for a microphone.
$hifi = "$env:RUNNER_TEMP\hifi"
Invoke-WebRequest https://download.vb-audio.com/Download_CABLE/HiFiCableAsioBridgeSetup_v1007.zip -OutFile "$hifi.zip"
Expand-Archive "$hifi.zip" $hifi -Force
$p = Start-Process (Get-ChildItem $hifi -Recurse -Filter *Setup*.exe | Select-Object -First 1).FullName '-i', '-h' -PassThru
Agree 30
if (-not $p.HasExited) { Snap '5-hifi'; $p.Kill() }
Write-Host 'with the stand-in for a microphone:'; $now = Devices; $now | Out-Host
function Id([string]$Kind, [string]$Name) { foreach ($l in $now) { if ("$l" -match "^$Kind\s+$Name.*(wasapi:\S+)\s*$") { return $Matches[1] } } }
$in = Id 'in' 'Hi-Fi Cable Output'; $out = Id 'out' 'CABLE Input'
Check 'there is a stand-in for a microphone' ($in -and $out)
# It changes nothing between its ends, so both need the same format: one comes with 48000 Hz, the other with 44100.
[Formats]::Same((Id 'out' 'Hi-Fi Cable Input').Substring(7), $in.Substring(7))

# The app, set to them and without filters, by its Start button.
$play = 'Hi-Fi Cable Input'; $cable = 'CABLE Input (VB-Audio Virtual'
Start-Process out\stage\better-mic.exe '--quit' -Wait
$app.WaitForExit(10000) | Out-Null
$file = "$env:BETTER_MIC_HOME\settings.json"
$s = Get-Content $file -Raw -Encoding UTF8 | ConvertFrom-Json
$s.input = $in; $s.output = $out; $s.chain = @(); $s.welcomed = $true; $s.running = $false
[IO.File]::WriteAllText($file, ($s | ConvertTo-Json -Depth 9 -Compress))
$app = Start-Process out\stage\better-mic.exe -PassThru
Start-Sleep 6
$app.Refresh()
# A server lets no app use a microphone. The app has to say so, and to go on once it may.
Check 'Start' (Press $app.MainWindowHandle 'Start')
Start-Sleep 2
Snap '6-refused'
function Said { (Tree $app.MainWindowHandle | ForEach-Object { $_.Current.Name } | Where-Object { $_ }) -join ' | ' }
Check 'a microphone Windows refuses is said to be one, with the place to allow it' ((Said) -match 'Windows does not let apps use this device.*Privacy & security')
# As a person does it: the switches of that page, from the top.
Start-Process 'ms-settings:privacy-microphone'
$page = Await 'Settings' 30
Start-Sleep 5
Snap '6-settings'
if ($page) {
    foreach ($round in 1..4) {
        $off = $null
        foreach ($e in $page.FindAll('Descendants', $all)) {
            $p = $null
            if ($e.Current.IsEnabled -and $e.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$p) -and $p.Current.ToggleState -eq 'Off') { $off = $p; Write-Host "switched on: $($e.Current.Name)"; break }
        }
        if (-not $off) { break }
        $off.Toggle(); Start-Sleep 2
    }
    Snap '6-switched'
    Get-Process SystemSettings -ErrorAction SilentlyContinue | Stop-Process -Force
}
Start-Sleep 1
Check 'Try again' (Press $app.MainWindowHandle 'Try again')
Start-Sleep 3
Snap '7-running'
Check 'once Windows allows it the app goes on, without a restart' ((Said) -notmatch 'has stopped|does not let apps')
Write-Host "the app: $(Said)"
Write-Host 'The stand-in by itself:'
python tools\compare\compare.py cable $play | Out-Host
Check 'the stand-in for a microphone changes nothing' ($LASTEXITCODE -eq 0)
python tools\compare\compare.py running $play $cable | Out-Host
Check 'what goes into the microphone comes out of the cable clean and as loud' ($LASTEXITCODE -eq 0)
cmd /c "out\live.exe measure out\compare\tones.f32 ""$cable"" ""$play"" out\compare\none.f32 2>&1" | Out-Host
Check 'nothing else can play into the cable meanwhile' ($LASTEXITCODE -ne 0)
Snap '8-still-running'
Start-Process out\stage\better-mic.exe '--quit' -Wait
$app.WaitForExit(10000) | Out-Null

# Both engines by turns, over the real cable.
if (Test-Path out\original\target\release\engine.exe) { python tools\compare\compare.py live $play $cable - 10 | Out-Host }
exit $script:bad