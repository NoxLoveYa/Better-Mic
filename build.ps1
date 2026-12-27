<#
.SYNOPSIS
Builds Better Mic for people: out\stage\better-mic.exe, and out\setup\Better Mic-Setup-<version>.exe around it.

It needs Blood 0.0.24 with Clang and the Build Tools of Visual Studio, and Inno Setup 6. The installer comes from
blood-ui-kit, which it clones into out\kit at the version the app uses.

.EXAMPLE
.\build.ps1
#>
param(
    # Blood 0.0.24, when it is not in the PATH.
    [string]$Blood = 'blood',
    # Signs the file at $args[0], for example { signtool sign /fd sha256 $args[0] }.
    [scriptblock]$Sign,
    # Only the program.
    [switch]$NoSetup
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
Push-Location $PSScriptRoot
try {
    $package = [IO.File]::ReadAllText("$PSScriptRoot\app\package.blood")
    if ($package -notmatch 'blood-ui-kit\.git", tag: "([^"]+)"') { throw 'app\package.blood names no version of blood-ui-kit.' }
    $tag = $Matches[1]
    if ($package -notmatch '(?m)^    version: "([^"]+)"') { throw 'app\package.blood has no version.' }
    $version = $Matches[1]
    $kit = "$PSScriptRoot\out\kit"
    $have = if (Test-Path "$kit\.git\buk-tag") { [IO.File]::ReadAllText("$kit\.git\buk-tag") } else { '' }
    # git writes to stderr, which is no error.
    if ($have -ne $tag) {
        if (Test-Path $kit) { Remove-Item $kit -Recurse -Force }
        git clone -q --depth 1 --branch $tag -c advice.detachedHead=false https://github.com/NoxLoveYa/blood-ui-kit.git $kit
        if ($LASTEXITCODE -ne 0) { throw "git ended with $LASTEXITCODE" }
        [IO.File]::WriteAllText("$kit\.git\buk-tag", $tag)
    }
    New-Item -ItemType Directory -Force "$PSScriptRoot\out\stage" | Out-Null
    & "$kit\tools\release.ps1" app.main out\stage\better-mic.exe -Blood $Blood
    if ($Sign) { & $Sign "$PSScriptRoot\out\stage\better-mic.exe" }
    # RNNoise and the font have to come with their licences.
    Copy-Item "$PSScriptRoot\setup\Licences.txt" "$PSScriptRoot\out\stage"
    if (-not $NoSetup) {
        & "$kit\installer\build.ps1" -App setup\app.iss -Script setup\setup.iss -Stage out\stage -Out out\setup -Version $version -Blood $Blood -Sign $Sign
    }
}
finally { Pop-Location }