param([Parameter(Mandatory=$true)][string]$Archive)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archiveName = [IO.Path]::GetFileName($Archive)
$checksum = (Get-Content -LiteralPath ($Archive + '.sha256') -Raw).Trim()
$digest = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($checksum -cne ($digest + '  ' + $archiveName)) { throw 'ZIP SHA256 or filename mismatch.' }
$zip = [IO.Compression.ZipFile]::OpenRead([IO.Path]::GetFullPath($Archive))
try {
    $entries = $zip.Entries
    $manifestEntry = @($entries | Where-Object { $_.FullName.Replace('\','/').EndsWith('/manifest.json') })
    if ($manifestEntry.Count -ne 1) { throw 'Expected one package manifest.' }
    $prefix = $manifestEntry[0].FullName.Replace('\','/').Substring(0, $manifestEntry[0].FullName.Replace('\','/').Length - 'manifest.json'.Length)
    $reader = [IO.StreamReader]::new($manifestEntry[0].Open())
    try { $manifest = $reader.ReadToEnd() | ConvertFrom-Json } finally { $reader.Dispose() }
    if ($manifest.protocol -notmatch '^[1-9][0-9]*$') { throw 'Invalid protocol version.' }
    $name = 'StashFinder-' + $manifest.version + '-windows-x64-portable'
    if ($prefix -cne ($name + '/') -or $archiveName -cne ($name + '.zip')) { throw 'Package name does not match the manifest.' }
    $required = @('StashFinder.exe','QuickSearch.cmd','portable.json','README.md','README.en.md','LICENSE',
        'third-party.md','third-party.en.md','PCRE2.txt','THIRD-PARTY-NOTICES.txt','COPYRIGHT-library.html')
    if (@($manifest.files).Count -ne $required.Count -or @($manifest.files.name | Sort-Object -Unique).Count -ne $required.Count -or $entries.Count -ne ($required.Count + 1) -or $manifest.architecture -ne 'windows-x64') { throw 'Unexpected package content or architecture.' }
    foreach ($expected in $manifest.files) {
        if ($expected.name -cnotin $required) { throw 'Unexpected package file.' }
        $entry = @($entries | Where-Object { $_.FullName.Replace('\','/') -ceq ($prefix + $expected.name) })
        if ($entry.Count -ne 1 -or $entry[0].Length -eq 0 -or $entry[0].Length -ne $expected.bytes) {
            throw ('Missing, duplicate or truncated file: ' + $expected.name)
        }
        $stream = $entry[0].Open()
        $buffer = [IO.MemoryStream]::new()
        $algorithm = [Security.Cryptography.SHA256]::Create()
        try {
            $stream.CopyTo($buffer)
            $bytes = $buffer.ToArray()
            $hash = ([BitConverter]::ToString($algorithm.ComputeHash($bytes))).Replace('-','').ToLowerInvariant()
        } finally { $algorithm.Dispose(); $buffer.Dispose(); $stream.Dispose() }
        if ($hash -cne $expected.sha256) { throw ('SHA256 mismatch: ' + $expected.name) }
        if ($expected.name -eq 'StashFinder.exe') {
            $pe = [BitConverter]::ToInt32($bytes, 0x3c)
            if ([BitConverter]::ToUInt16($bytes, 0) -ne 0x5a4d -or [BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550 -or
                [BitConverter]::ToUInt16($bytes, $pe + 4) -ne 0x8664) { throw 'Expected an x64 Windows executable.' }
            # Removing NULs also exposes ASCII path fragments in wide strings.
            $text = [Text.Encoding]::UTF8.GetString($bytes).Replace([string][char]0, '').Replace('/', '\')
            if ($text -match '[a-z]:\\Users\\|\\\.cargo\\registry\\|\\\.rustup\\toolchains\\' -or
                $text.IndexOf((Split-Path $PSScriptRoot -Parent) + '\', [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw 'Local build path in executable. Rebuild with path remapping.'
            }
        }
    }
    $markerEntry = @($entries | Where-Object { $_.Name -ceq 'portable.json' })[0]
    $reader = [IO.StreamReader]::new($markerEntry.Open())
    try { $marker = $reader.ReadToEnd() | ConvertFrom-Json } finally { $reader.Dispose() }
    if ($marker.version -ne 1) { throw 'Invalid portable marker.' }
    Write-Output 'Portable archive: content and SHA256 checks passed.'
} finally { $zip.Dispose() }
