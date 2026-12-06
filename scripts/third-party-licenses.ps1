# Junta as licenças das bibliotecas usadas. O texto vai embutido no keep.exe
# (Configurações > Licenças), então não há arquivos soltos na distribuição.
# Rode de novo ao mudar dependências; o build de publicação sempre regenera.
# Um pacote sem arquivo de licença recebe o texto padrão dela e os autores declarados; sem
# texto conhecido, o script falha. -Metadata (um JSON do cargo metadata) é usado nos testes.
param(
    [string]$Output = "$PSScriptRoot\..\app\assets\THIRD-PARTY-LICENSES.txt",
    [string]$Metadata
)

$ErrorActionPreference = 'Stop'
if ($Metadata) {
    $json = [IO.File]::ReadAllText($Metadata)
} else {
    # O cargo escreve em UTF-8; sem isto, o Windows PowerShell estraga os acentos dos autores.
    $console = [Console]::OutputEncoding
    [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
    try {
        $json = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc --manifest-path "$PSScriptRoot\..\app\Cargo.toml"
        if ($LASTEXITCODE) { throw "O cargo metadata falhou." }
    } finally {
        [Console]::OutputEncoding = $console
    }
}

# Inclui as bibliotecas baixadas e as cópias ajustadas em app\vendor.
$libraries = @(($json | ConvertFrom-Json).packages | Where-Object { $_.source -or $_.manifest_path -like '*\vendor\*' })

# Espaços e quebras de linha são padronizados: o mesmo texto, formatado diferente, conta uma vez.
function Read-Text([string]$path) {
    $raw = [IO.File]::ReadAllText($path) -replace "`r`n", "`n"
    (($raw -split "`n`n+") | ForEach-Object { ($_ -replace '\s+', ' ').Trim() } | Where-Object { $_ }) -join "`n`n"
}

# De onde vem cada texto padrão: arquivos do próprio repositório ou de bibliotecas que o Keep
# já usa. A frase conferida impede que um arquivo trocado passe por outra licença.
# A ordem é a de preferência quando o pacote deixa escolher ("A OR B").
$standard = [ordered]@{
    'MIT'             = @{ Package = $null; File = '..\LICENSE'; Marker = 'Permission is hereby granted, free of charge' }
    'Apache-2.0'      = @{ Package = 'serde'; File = 'LICENSE-APACHE'; Marker = 'END OF TERMS AND CONDITIONS' }
    'BSL-1.0'         = @{ Package = 'error-code'; File = 'LICENSE'; Marker = 'Boost Software License - Version 1.0' }
    'OFL-1.1'         = @{ Package = 'epaint_default_fonts'; File = 'fonts\OFL.txt'; Marker = 'SIL OPEN FONT LICENSE Version 1.1' }
    'Ubuntu-font-1.0' = @{ Package = 'epaint_default_fonts'; File = 'fonts\UFL.txt'; Marker = 'UBUNTU FONT LICENCE Version 1.0' }
}

function Get-StandardText([string]$id) {
    $source = $standard[$id]
    if ($source.Package) {
        $donor = $libraries | Where-Object { $_.name -eq $source.Package } | Sort-Object version | Select-Object -First 1
        if (-not $donor) { throw "Falta o pacote $($source.Package), de onde vem o texto de $id." }
        $path = Join-Path (Split-Path $donor.manifest_path) $source.File
    } else {
        $path = Join-Path $PSScriptRoot $source.File
    }
    $text = Read-Text $path
    if (-not $text.Contains($source.Marker)) { throw "$path não traz o texto de $id." }
    # Do LICENSE do Keep vale só o texto, sem o nome de quem fez o Keep.
    if ($id -eq 'MIT') { $text = "MIT License`n`n" + $text.Substring($text.IndexOf($source.Marker)) }
    $text
}

# As licenças a copiar para uma expressão SPDX: uma por parte ligada por AND.
# Devolve vazio se alguma parte não tiver texto conhecido, ou tiver parênteses que não são
# lidos por inteiro: escolher uma licença ali poderia deixar outra obrigatória de fora.
function Select-Licenses([string]$expression) {
    $ids = @(foreach ($part in $expression -split '\s+AND\s+(?![^()]*\))') {
        $inner = $part.Trim(' ()')
        if ($inner -match '[()]|\sAND\s') { return }
        $choices = $inner -split '\s+OR\s+|/'
        $id = $standard.Keys | Where-Object { $choices -contains $_ } | Select-Object -First 1
        if (-not $id) { return }
        $id
    })
    $ids
}

# Muitas bibliotecas trazem exatamente o mesmo texto; cada texto aparece uma vez só.
$groups = [ordered]@{}
$unknown = New-Object System.Collections.Generic.List[string]
foreach ($package in $libraries | Sort-Object name, version) {
    $root = Split-Path $package.manifest_path
    $label = "$($package.name) $($package.version) ($($package.license))"
    $files = @(Get-ChildItem $root -File | Where-Object { $_.Name -match '^(LICEN[SC]E|COPYING|NOTICE)' } | Sort-Object Name)
    if ($package.license_file) { $files += @(Get-Item (Join-Path $root $package.license_file)) }
    # Há pacotes com uma pasta de licenças (o Windows não diferencia LICENSES de licenses).
    $folder = @(Get-ChildItem "$root\LICENSES" -File -Recurse -ErrorAction SilentlyContinue | Sort-Object FullName)
    # Um NOTICE sozinho não é a licença.
    $own = $package.license_file -or $folder -or ($files | Where-Object { $_.Name -match '^(LICEN[SC]E|COPYING)' })
    $files += $folder
    # Inclui licenças de código C embutido, como a libopus, e das fontes embutidas do egui.
    $files += @(Get-ChildItem "$root\opus" -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -eq 'COPYING' })
    if ($package.name -eq 'epaint_default_fonts') {
        $files += @(Get-ChildItem "$root\fonts" -Filter *.txt -File | Sort-Object Name)
    }
    $texts = @($files | ForEach-Object { Read-Text $_.FullName })
    if (-not $own) {
        $ids = @(Select-Licenses $package.license)
        if (-not $ids) {
            $unknown.Add($label)
            continue
        }
        $texts = @('Sem arquivo de licença no pacote: segue o texto padrão, com os autores declarados ao lado de cada nome.') +
            @($ids | ForEach-Object { Get-StandardText $_ }) + $texts
        if ($package.authors) { $label += "; autores: $($package.authors -join ', ')" }
    }
    $body = ($texts | Select-Object -Unique) -join "`n`n"
    if (-not $groups.Contains($body)) { $groups[$body] = New-Object System.Collections.Generic.List[string] }
    $groups[$body].Add($label)
}
if ($unknown.Count) {
    [Console]::Error.WriteLine("Sem arquivo de licenca e sem texto conhecido:`n$($unknown -join "`n")")
    exit 1
}

$text = New-Object System.Text.StringBuilder
[void]$text.AppendLine("Keep")
[void]$text.AppendLine([IO.File]::ReadAllText("$PSScriptRoot\..\LICENSE"))
[void]$text.AppendLine()
[void]$text.AppendLine("Keep usa as bibliotecas abaixo. Cada texto de licença vale para os pacotes listados acima dele.")
foreach ($entry in $groups.GetEnumerator()) {
    [void]$text.AppendLine()
    [void]$text.AppendLine(('=' * 78))
    foreach ($name in $entry.Value) { [void]$text.AppendLine($name) }
    [void]$text.AppendLine(('-' * 78))
    [void]$text.AppendLine($entry.Key)
}
New-Item -ItemType Directory -Force (Split-Path $Output) | Out-Null
[IO.File]::WriteAllText($Output, $text.ToString().Replace("`r`n", "`n"), (New-Object Text.UTF8Encoding $false))
Write-Host ("Licenças em {0} ({1} textos, {2} pacotes)" -f $Output, $groups.Count, $libraries.Count)
