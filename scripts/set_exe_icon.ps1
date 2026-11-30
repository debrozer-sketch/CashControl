# Внедрение icon.ico в exe без windres/rc: Win32 UpdateResource через .NET.
# ICO разбирается вручную: RT_ICON на каждое изображение + RT_GROUP_ICON.
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$Ico = (Join-Path $PSScriptRoot "..\icon.ico")
)
$ErrorActionPreference = "Stop"

Add-Type -Namespace Win32 -Name Res -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
public static extern System.IntPtr BeginUpdateResource(string pFileName, bool bDeleteExistingResources);
[System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
public static extern bool UpdateResource(System.IntPtr hUpdate, System.IntPtr lpType, System.IntPtr lpName, ushort wLanguage, byte[] lpData, uint cbData);
[System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
public static extern bool EndUpdateResource(System.IntPtr hUpdate, bool fDiscard);
"@

$bytes = [System.IO.File]::ReadAllBytes((Resolve-Path $Ico))
$count = [BitConverter]::ToUInt16($bytes, 4)
if ([BitConverter]::ToUInt16($bytes, 2) -ne 1) { throw "not an .ico file" }

$images = @()
$groupEntries = New-Object System.Collections.Generic.List[byte[]]
for ($i = 0; $i -lt $count; $i++) {
    $off = 6 + 16 * $i
    $dir = [byte[]]$bytes[$off..($off + 15)]
    $len = [BitConverter]::ToUInt32($bytes, $off + 8)
    $src = [BitConverter]::ToUInt32($bytes, $off + 12)
    $images += , [byte[]]$bytes[$src..($src + $len - 1)]
    $groupEntries += , $dir
}

$h = [Win32.Res]::BeginUpdateResource((Resolve-Path $Exe), $false)
if ($h -eq [System.IntPtr]::Zero) { throw "BeginUpdateResource failed" }

try {
    for ($i = 0; $i -lt $images.Count; $i++) {
        $id = [System.IntPtr]($i + 1)
        $ok = [Win32.Res]::UpdateResource($h, [System.IntPtr]3, $id, 1033, $images[$i], $images[$i].Length)
        if (-not $ok) { throw "UpdateResource RT_ICON #$($i+1) failed (err $([System.Runtime.InteropServices.Marshal]::GetLastWin32Error()))" }
    }

    # RT_GROUP_ICON: заголовок 6 байт + записи 14 байт (dwImageOffset -> nID)
    $group = New-Object System.Collections.Generic.List[byte]
    $group.AddRange([byte[]]@(0, 0, 1, 0))
    $group.AddRange([BitConverter]::GetBytes([uint16]$images.Count))
    for ($i = 0; $i -lt $groupEntries.Count; $i++) {
        $e = [byte[]]$groupEntries[$i]
        $group.AddRange([byte[]]$e[0..12])             # ширина/высота/цвета/резерв/планы/глубина/размер
        $group.AddRange([BitConverter]::GetBytes([uint16]($i + 1)))  # nID
    }
    $g = $group.ToArray()
    $ok = [Win32.Res]::UpdateResource($h, [System.IntPtr]14, [System.IntPtr]1, 1033, $g, $g.Length)
    if (-not $ok) { throw "UpdateResource RT_GROUP_ICON failed (err $([System.Runtime.InteropServices.Marshal]::GetLastWin32Error()))" }

    if (-not [Win32.Res]::EndUpdateResource($h, $false)) { throw "EndUpdateResource failed (err $([System.Runtime.InteropServices.Marshal]::GetLastWin32Error()))" }
} catch {
    [void][Win32.Res]::EndUpdateResource($h, $true)
    throw
}

Write-Host "icon: $Exe <- $Ico ($($images.Count) изображений)"
