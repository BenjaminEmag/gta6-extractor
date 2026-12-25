# Builds the Windows download: dist\gta6-extract-v<version>-windows-x64.zip and its .sha256 file.
# Run it from anywhere: powershell -File package.ps1. The release workflow runs the same script.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
function Test-Exit($what) { if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" } }

$target = 'x86_64-pc-windows-msvc'
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }

# The C runtime goes into the program, and no folder of this PC does (the last prefix that fits wins).
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$env:USERPROFILE=home"
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$PSScriptRoot=gta6-extractor"
) -join [char]0x1f
$env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target\package'
cargo build --release --locked -p gta6-extract --target $target
Test-Exit 'cargo build'

$metadata = cargo metadata --format-version 1 --locked | Out-String | ConvertFrom-Json
Test-Exit 'cargo metadata'
$version = ($metadata.packages | Where-Object name -eq 'gta6-extract').version
$name = "gta6-extract-v$version-windows-x64"

# The licence texts of the libraries inside the program; only those it is really built from.
$used = cargo tree --locked -p gta6-extract --target $target -e normal --prefix none -f '{p}' |
    ForEach-Object { ($_ -split ' ')[0..1] -join ' ' } | Sort-Object -Unique
Test-Exit 'cargo tree'
$text = New-Object Text.StringBuilder
[void]$text.AppendLine("Licence texts of the Rust libraries in gta6-extract $version.")
[void]$text.AppendLine('The Rust standard library is in it too: MIT OR Apache-2.0, https://github.com/rust-lang/rust')
foreach ($package in $metadata.packages | Where-Object { $_.source -and "$($_.name) v$($_.version)" -in $used } | Sort-Object name, version) {
    $files = @(Get-ChildItem -File (Split-Path $package.manifest_path) |
        Where-Object Name -Match '^(licen[sc]e|copying|copyright|notice|unlicense|third_party)' | Sort-Object Name)
    if (-not $files) { throw "$($package.name) has no licence file" }
    [void]$text.AppendLine("`n$('=' * 100)`n$($package.name) $($package.version), $($package.license), $($package.repository)")
    foreach ($file in $files) {
        [void]$text.AppendLine("`n--- $($file.Name)`n`n$([IO.File]::ReadAllText($file.FullName))")
    }
}
$licences = Join-Path $env:CARGO_TARGET_DIR 'THIRD_PARTY_LICENSES.txt'
[IO.File]::WriteAllText($licences, $text.ToString().Replace("`r`n", "`n").Replace("`n", "`r`n"))

$files = [ordered]@{
    'gta6-extract.exe' = Join-Path $env:CARGO_TARGET_DIR "$target\release\gta6-extract.exe"
    'THIRD_PARTY_LICENSES.txt' = $licences
}
foreach ($file in 'README.md', 'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.md', 'vendor/sixng-core/THIRD_PARTY_NOTICES.md', 'vendor/sixng-core/CHANGES.md') {
    $files[$file] = Join-Path $PSScriptRoot $file
}

# Written by hand: Compress-Archive of Windows PowerShell may put backslashes in the names.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$dist = Join-Path $PSScriptRoot 'dist'
[void](New-Item -ItemType Directory -Force $dist)
$zip = Join-Path $dist "$name.zip"
if (Test-Path $zip) { Remove-Item $zip }
$when = [DateTimeOffset]::Parse((git log -1 --format=%cI), [Globalization.CultureInfo]::InvariantCulture).ToUniversalTime()
$archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
try {
    foreach ($entry in $files.GetEnumerator()) {
        $made = $archive.CreateEntry($entry.Key)
        $made.LastWriteTime = $when
        $bytes = [IO.File]::ReadAllBytes($entry.Value)
        $stream = $made.Open()
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Dispose()
    }
} finally { $archive.Dispose() }

$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$zip.sha256", "$hash  $name.zip`n")
"$zip`n$((Get-Item $zip).Length) bytes`nSHA-256 $hash"
