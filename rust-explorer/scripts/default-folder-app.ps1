<#
.SYNOPSIS
    Opens folders and drives with My Explorer for the current user, or undoes that.
.DESCRIPTION
    Copies the app and this script to %LOCALAPPDATA%\Programs\MyExplorer, so that cleaning
    the build folder cannot leave Windows without a folder app. Then registers the "open"
    verb for Directory and Drive under HKCU.

    Never touches the Folder class: it also covers Control Panel and other virtual folders.
.PARAMETER Restore
    Gives folders and drives back to File Explorer. The app and its settings stay.
#>
param([switch]$Restore)
$ErrorActionPreference = 'Stop'

$app = Join-Path $env:LOCALAPPDATA 'Programs\MyExplorer'
$exe = Join-Path $app 'my-explorer.exe'
$command = "`"$exe`" `"%1`""
$classes = 'Directory', 'Drive'
$hkcu = [Microsoft.Win32.Registry]::CurrentUser

function Get-DefaultValue([string]$Path) {
    $key = $hkcu.OpenSubKey($Path)
    if ($key) { try { $key.GetValue('') } finally { $key.Close() } }
}

function Set-DefaultValue([string]$Path, [string]$Value) {
    $key = $hkcu.CreateSubKey($Path)
    try { $key.SetValue('', $Value) } finally { $key.Close() }
}

function Remove-KeyIfEmpty([string]$Path) {
    $key = $hkcu.OpenSubKey($Path)
    if (-not $key) { return }
    $empty = $key.SubKeyCount -eq 0 -and $key.ValueCount -eq 0
    $key.Close()
    if ($empty) { $hkcu.DeleteSubKey($Path) }
}

function Remove-Registration {
    foreach ($class in $classes) {
        $shell = "Software\Classes\$class\shell"
        if ((Get-DefaultValue "$shell\open\command") -ne $command) { continue }
        $hkcu.DeleteSubKeyTree("$shell\open")
        if ((Get-DefaultValue $shell) -eq 'open') {
            $key = $hkcu.OpenSubKey($shell, $true)
            try { $key.DeleteValue('') } finally { $key.Close() }
        }
        Remove-KeyIfEmpty $shell
        Remove-KeyIfEmpty "Software\Classes\$class"
    }
}

function Update-Shell {
    Add-Type -Namespace MyExplorer -Name Shell -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("shell32.dll")]
public static extern void SHChangeNotify(int id, uint flags, System.IntPtr a, System.IntPtr b);
"@
    # SHCNE_ASSOCCHANGED
    [MyExplorer.Shell]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
}

if ($Restore) {
    Remove-Registration
    Update-Shell
    Write-Host 'Folders and drives open with File Explorer again.'
    return
}

# Someone else's registration is not ours to replace: undoing this could not bring it back.
foreach ($class in $classes) {
    $shell = "Software\Classes\$class\shell"
    $current = Get-DefaultValue "$shell\open\command"
    $verb = Get-DefaultValue $shell
    if (($current -and $current -ne $command) -or ($verb -and $verb -ne 'open')) {
        throw "Another app already handles $class ($verb $current). Nothing was changed."
    }
}

$built = Join-Path $PSScriptRoot '..\..\target\release\my-explorer.exe'
if (Test-Path -LiteralPath $built) {
    New-Item -ItemType Directory -Path $app -Force | Out-Null
    Copy-Item -LiteralPath $built -Destination $exe -Force
    Copy-Item -LiteralPath $PSCommandPath -Destination $app -Force
} elseif (-not (Test-Path -LiteralPath $exe)) {
    throw 'Build the app first: cargo build --release'
}

try {
    foreach ($class in $classes) {
        $shell = "Software\Classes\$class\shell"
        Set-DefaultValue "$shell\open\command" $command
        Set-DefaultValue $shell 'open'
    }
} catch {
    Remove-Registration
    throw
}
Update-Shell
Write-Host 'Folders and drives now open with My Explorer. To undo, run:'
Write-Host "& `"$(Join-Path $app 'default-folder-app.ps1')`" -Restore"
