# Junta as licenças das bibliotecas usadas, para distribuir junto com o app.
param([string]$Output = "$PSScriptRoot\..\installer\Output\THIRD-PARTY-LICENSES.txt")

$ErrorActionPreference = 'Stop'
$manifest = "$PSScriptRoot\..\app\Cargo.toml"
$metadata = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc --manifest-path $manifest |
    ConvertFrom-Json

New-Item -ItemType Directory -Force (Split-Path $Output) | Out-Null
$text = New-Object System.Text.StringBuilder
# Inclui as bibliotecas baixadas e as cópias ajustadas em app\vendor.
$libraries = $metadata.packages | Where-Object { $_.source -or $_.manifest_path -like '*\vendor\*' }
foreach ($package in $libraries | Sort-Object name, version) {
    [void]$text.AppendLine(('=' * 78))
    [void]$text.AppendLine("$($package.name) $($package.version) - $($package.license)")
    [void]$text.AppendLine($package.repository)
    $root = Split-Path $package.manifest_path
    # Inclui licenças de código C embutido, como a libopus.
    $files = @(Get-ChildItem $root -File | Where-Object { $_.Name -match '^(LICEN[SC]E|COPYING|NOTICE)' })
    $files += @(Get-ChildItem "$root\opus" -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -eq 'COPYING' })
    foreach ($file in $files) {
        [void]$text.AppendLine("--- $($file.Name)")
        [void]$text.AppendLine([IO.File]::ReadAllText($file.FullName))
    }
}
[IO.File]::WriteAllText($Output, $text.ToString())
Write-Host "Licenças em $Output"
