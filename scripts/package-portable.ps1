param(
    [string]$OutputDirectory,
    [string]$BinaryDirectory,
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Import-Module (Join-Path $PSHOME 'Modules/Microsoft.PowerShell.Utility/Microsoft.PowerShell.Utility.psd1')
$projectRoot = Split-Path $PSScriptRoot -Parent
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $projectRoot ('.local\packages\' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss')) }
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $OutputDirectory) { throw 'OutputDirectory must be a new directory; existing packages are never overwritten.' }
if (-not $BinaryDirectory) { $BinaryDirectory = Join-Path $projectRoot 'target\release' }
$BinaryDirectory = [IO.Path]::GetFullPath($BinaryDirectory)
$version = (Get-Content -LiteralPath (Join-Path $projectRoot 'ui\src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version
$protocol = & (Join-Path $PSScriptRoot 'protocol-version.ps1')
Push-Location $projectRoot
try {
    $uiVersion = (Get-Content -LiteralPath 'ui\package.json' -Raw | ConvertFrom-Json).version
    $workspace = & cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $uiVersion -cne $version -or @($workspace.packages | Where-Object { $_.version -cne $version }).Count) {
        throw 'Rust, UI and Tauri versions must match.'
    }
    if (-not $SkipBuild) {
        if ($BinaryDirectory -ne (Join-Path $projectRoot 'target\release')) { throw 'Custom BinaryDirectory requires -SkipBuild.' }
        # Encoded flags keep paths with spaces intact. Scope remapping to this release build.
        $originalFlags = $env:CARGO_ENCODED_RUSTFLAGS
        $cargoHome = if ($env:CARGO_HOME) { [IO.Path]::GetFullPath($env:CARGO_HOME) } else { Join-Path $HOME '.cargo' }
        $sysroot = & rustc --print sysroot
        if ($LASTEXITCODE -ne 0) { throw 'Cannot locate the Rust toolchain.' }
        try {
            $flags = @(
                if ($originalFlags) { $originalFlags } elseif ($env:RUSTFLAGS) { $env:RUSTFLAGS.Trim() -split '\s+' }
                "--remap-path-prefix=$projectRoot=/workspace"
                "--remap-path-prefix=$cargoHome=/cargo"
                "--remap-path-prefix=$sysroot=/toolchain"
            )
            $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
            & pnpm --dir ui run tauri build --no-bundle -- -- --locked
            if ($LASTEXITCODE -ne 0) { throw 'Desktop release build failed.' }
        } finally { $env:CARGO_ENCODED_RUSTFLAGS = $originalFlags }
    }
    $binary = Join-Path $BinaryDirectory 'stashfinder-desktop.exe'
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($binary)
    if ($info.ProductName -cne 'StashFinder' -or $info.ProductVersion -cne $version) { throw 'Unexpected executable product or version.' }
    $revision = (& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot determine source revision.' }
    $modified = [bool](@(& git status --porcelain).Count)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot determine working tree status.' }
    if ($env:GITHUB_REF_TYPE -eq 'tag' -and ($SkipBuild -or $modified -or $env:GITHUB_REF_NAME -cne "v$version")) {
        throw 'Tag builds require a clean source build matching the version tag.'
    }
    $name = 'StashFinder-' + $version + '-windows-x64-portable'
    $folder = Join-Path $OutputDirectory $name
    $sources = [ordered]@{
        'StashFinder.exe' = $binary
        'README.md' = (Join-Path $projectRoot 'docs\portable.md')
        'README.en.md' = (Join-Path $projectRoot 'docs\portable.en.md')
        'LICENSE' = (Join-Path $projectRoot 'LICENSE')
        'PCRE2.txt' = (Join-Path $projectRoot 'docs\licenses\PCRE2.txt')
        'third-party.md' = (Join-Path $projectRoot 'docs\third-party.md')
        'third-party.en.md' = (Join-Path $projectRoot 'docs\third-party.en.md')
    }
    foreach ($source in $sources.Values) {
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw ('Missing package input: ' + $source) }
    }
    New-Item -ItemType Directory -Path $folder | Out-Null
    & node scripts/portable-notices.mjs $folder
    if ($LASTEXITCODE -ne 0) { throw 'Cannot assemble third-party notices.' }
    foreach ($entry in $sources.GetEnumerator()) { Copy-Item -LiteralPath $entry.Value -Destination (Join-Path $folder $entry.Key) }
    foreach ($readme in @(@('README.md','(portable.en.md)','(README.en.md)'), @('README.en.md','(portable.md)','(README.md)'))) {
        $path = Join-Path $folder $readme[0]
        [IO.File]::WriteAllText($path, ([IO.File]::ReadAllText($path).Replace($readme[1], $readme[2])), [Text.UTF8Encoding]::new($false))
    }
    [IO.File]::WriteAllText((Join-Path $folder 'portable.json'), '{"version":1}', [Text.UTF8Encoding]::new($false))
    [IO.File]::WriteAllText((Join-Path $folder 'QuickSearch.cmd'), '@start "" "%~dp0StashFinder.exe" --quick-search' + "`r`n", [Text.Encoding]::ASCII)
    $files = @(Get-ChildItem -LiteralPath $folder -File | Sort-Object Name | ForEach-Object {
        [ordered]@{ name = $_.Name; bytes = $_.Length; sha256 = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant() }
    })
    $manifest = [ordered]@{
        version = $version; architecture = 'windows-x64'; protocol = $protocol
        source_revision = $revision; source_modified = $modified; built_from_source = (-not $SkipBuild.IsPresent)
        packaged_at_utc = [DateTime]::UtcNow.ToString('o'); files = $files
    }
    [IO.File]::WriteAllText((Join-Path $folder 'manifest.json'), ($manifest | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
    $archive = Join-Path $OutputDirectory ($name + '.zip')
    Compress-Archive -LiteralPath $folder -DestinationPath $archive -CompressionLevel Optimal
    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText(($archive + '.sha256'), ($hash + '  ' + [IO.Path]::GetFileName($archive) + "`n"), [Text.UTF8Encoding]::new($false))
    & (Join-Path $PSScriptRoot 'verify-portable-package.ps1') -Archive $archive
    [pscustomobject]@{ Archive = $archive; Folder = $folder; SHA256 = $hash; SourceModified = $modified }
} finally { Pop-Location }
