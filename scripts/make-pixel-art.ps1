# Gera a versão em pixel art da logo e dos ícones do Keep, a partir dos desenhos de design/:
#   app/assets/keep.ico              ícone do executável, da barra de tarefas e da bandeja
#   app/assets/keep.png              ícone da janela (256 px)
#   app/assets/pixel/logo.png        logotipo completo da tela de entrada (128x72, ampliado sem filtro)
#   app/assets/pixel/keep_badge.png  selo da barra lateral (32x32)
#   design/keep-logo-pixel.png       logotipo para o README (ampliado 4x)
# Cada tamanho é desenhado na própria grade, com paleta fixa e sem suavização, para
# ficar nítido. Rode de novo só se mudar o desenho. Usa o Microsoft Edge para desenhar os SVG.
param([string]$PreviewDir)
Add-Type -AssemblyName System.Drawing
$ErrorActionPreference = 'Stop'
$design = (Resolve-Path (Join-Path $PSScriptRoot '..\design')).Path
$assets = (Resolve-Path (Join-Path $PSScriptRoot '..\app\assets')).Path
$pixelDir = Join-Path $assets 'pixel'
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
if (-not (Test-Path $edge)) { $edge = "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe" }
$work = Join-Path ([IO.Path]::GetTempPath()) ("keep-pixel-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $work | Out-Null

# As cores do tema e as da logo oficial: nada fora desta lista aparece nos desenhos.
$palette = @(
    @(22, 19, 23),     # tinta (olhos, focinho, contorno)
    @(13, 11, 14),     # focinho escuro
    @(74, 68, 77),     # brilho do focinho
    @(71, 82, 196),    # índigo
    @(255, 255, 255),  # branco
    @(205, 210, 250),  # branco azulado (bordas das letras)
    @(189, 122, 72),   # cobre
    @(168, 102, 59),   # aba do chapéu
    @(149, 85, 48),    # marrom
    @(138, 79, 45),    # aba, parte de baixo
    @(94, 49, 24)      # sombra do chapéu
)

function Render([string]$svg, [int]$width, [int]$height) {
    $name = [IO.Path]::GetFileNameWithoutExtension($svg)
    $source = ([Uri](Join-Path $design $svg)).AbsoluteUri
    $page = Join-Path $work "$name.html"
    Set-Content $page "<!doctype html><body style='margin:0'><img src='$source' style='display:block;width:${width}px;height:${height}px'>" -Encoding utf8
    $shot = Join-Path $work "$name.png"
    $arguments = @('--headless=new', '--disable-gpu', '--hide-scrollbars', '--force-device-scale-factor=1',
        "--user-data-dir=`"$work\perfil`"", '--default-background-color=00000000',
        "--window-size=$($width + 200),$($height + 200)", "--screenshot=`"$shot`"", "`"$(([Uri]$page).AbsoluteUri)`"")
    Start-Process $edge -ArgumentList $arguments -Wait
    for ($i = 0; $i -lt 100 -and -not (Test-Path $shot); $i++) { Start-Sleep -Milliseconds 100 }
    $full = [System.Drawing.Image]::FromFile($shot)
    $cropped = New-Object System.Drawing.Bitmap $width, $height, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($cropped)
    $area = New-Object System.Drawing.Rectangle 0, 0, $width, $height
    $g.DrawImage($full, $area, $area, [System.Drawing.GraphicsUnit]::Pixel)
    $g.Dispose(); $full.Dispose()
    $cropped
}

# Reduz para a grade pedida (média das cores) e troca cada ponto pela cor mais próxima da paleta.
function Pixelate($bitmap, [int]$w, [int]$h) {
    $small = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($small)
    $g.InterpolationMode = 'HighQualityBicubic'; $g.PixelOffsetMode = 'HighQuality'
    $g.CompositingQuality = 'HighQuality'
    $g.DrawImage($bitmap, (New-Object System.Drawing.Rectangle 0, 0, $w, $h))
    $g.Dispose()
    for ($y = 0; $y -lt $h; $y++) {
        for ($x = 0; $x -lt $w; $x++) {
            $c = $small.GetPixel($x, $y)
            if ($c.A -lt 128) { $small.SetPixel($x, $y, [System.Drawing.Color]::Transparent); continue }
            $best = $null; $bestDistance = [double]::MaxValue
            foreach ($p in $palette) {
                $dr = $c.R - $p[0]; $dg = $c.G - $p[1]; $db = $c.B - $p[2]
                $d = 2 * $dr * $dr + 4 * $dg * $dg + 3 * $db * $db
                if ($d -lt $bestDistance) { $bestDistance = $d; $best = $p }
            }
            $small.SetPixel($x, $y, [System.Drawing.Color]::FromArgb(255, $best[0], $best[1], $best[2]))
        }
    }
    $small
}

# Reduz um desenho já em pixels para uma grade menor escolhendo, em cada bloco, a cor que
# mais aparece (sem misturar cores). Em empate, vence a que não é o fundo.
function Reduce($bitmap, [int]$n) {
    $result = New-Object System.Drawing.Bitmap $n, $n, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $s = $bitmap.Width / $n
    $background = [System.Drawing.Color]::FromArgb(255, 71, 82, 196).ToArgb()
    for ($y = 0; $y -lt $n; $y++) {
        for ($x = 0; $x -lt $n; $x++) {
            $count = @{}
            for ($sy = [Math]::Floor($y * $s); $sy -lt [Math]::Ceiling(($y + 1) * $s); $sy++) {
                for ($sx = [Math]::Floor($x * $s); $sx -lt [Math]::Ceiling(($x + 1) * $s); $sx++) {
                    $key = $bitmap.GetPixel($sx, $sy).ToArgb()
                    $count[$key] = 1 + [int]$count[$key]
                }
            }
            $best = 0; $bestCount = -1
            foreach ($key in $count.Keys) {
                $score = $count[$key] * 2 + $(if ($key -ne $background) { 1 } else { 0 })
                if ($key -eq 0) { $score = $count[$key] * 2 }
                if ($score -gt $bestCount) { $bestCount = $score; $best = $key }
            }
            $result.SetPixel($x, $y, [System.Drawing.Color]::FromArgb($best))
        }
    }
    $result
}
# O tamanho de 16 px é desenhado à mão: reduzido de um desenho maior, ele vira um borrão.
function FromGrid([string[]]$rows) {
    $colors = @{
        'B' = @(71, 82, 196); 'H' = @(189, 122, 72); 'D' = @(138, 79, 45); 'K' = @(22, 19, 23)
        'W' = @(255, 255, 255); 'G' = @(74, 68, 77)
    }
    $bitmap = New-Object System.Drawing.Bitmap $rows[0].Length, $rows.Count, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    for ($y = 0; $y -lt $rows.Count; $y++) {
        for ($x = 0; $x -lt $rows[$y].Length; $x++) {
            $key = [string]$rows[$y][$x]
            if ($colors.ContainsKey($key)) {
                $c = $colors[$key]
                $bitmap.SetPixel($x, $y, [System.Drawing.Color]::FromArgb(255, $c[0], $c[1], $c[2]))
            }
        }
    }
    $bitmap
}
# Amplia sem filtro: cada ponto vira um bloco inteiro.
function Enlarge($bitmap, [int]$factor) {
    $w = $bitmap.Width * $factor; $h = $bitmap.Height * $factor
    $big = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($big)
    $g.InterpolationMode = 'NearestNeighbor'; $g.PixelOffsetMode = 'Half'
    $g.DrawImage($bitmap, (New-Object System.Drawing.Rectangle 0, 0, $w, $h), 0, 0, $bitmap.Width, $bitmap.Height, [System.Drawing.GraphicsUnit]::Pixel)
    $g.Dispose()
    $big
}

function Png($bitmap) {
    $stream = New-Object System.IO.MemoryStream
    $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
    return , $stream.ToArray()
}

# Tamanhos pequenos em bitmap (o formato que todo o Windows entende); de 128 em diante, PNG.
function Dib($bitmap) {
    $size = $bitmap.Width
    $stream = New-Object System.IO.MemoryStream
    $w = New-Object System.IO.BinaryWriter $stream
    $w.Write([uint32]40); $w.Write([int32]$size); $w.Write([int32]($size * 2))
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]0)
    $w.Write([uint32]0); $w.Write([int32]0); $w.Write([int32]0); $w.Write([uint32]0); $w.Write([uint32]0)
    for ($y = $size - 1; $y -ge 0; $y--) {
        for ($x = 0; $x -lt $size; $x++) {
            $c = $bitmap.GetPixel($x, $y)
            $w.Write([byte]$c.B); $w.Write([byte]$c.G); $w.Write([byte]$c.R); $w.Write([byte]$c.A)
        }
    }
    $w.Write((New-Object byte[] ([Math]::Ceiling($size / 32) * 4 * $size)))
    $w.Flush()
    return , $stream.ToArray()
}

try {
    $detailed = Render 'keep-icone.svg' 1024 1024
    $simple = Render 'keep-icone-pequeno.svg' 1024 1024

    # O desenho de 64 px é a base: os menores saem dele, bloco a bloco, para não borrar.
    $natives = @{}
    $natives[64] = Pixelate $detailed 64 64
    $natives[48] = Pixelate $detailed 48 48
    $natives[32] = Reduce $natives[64] 32
    $natives[24] = Reduce $natives[48] 24
    $natives[16] = FromGrid @(
        '..BBBBBBBBBBBB..',
        '.BBBBBBBBBBBBBB.',
        'BBBBBHHHHHHBBBBB',
        'BBBBHHHHHHHHBBBB',
        'BBBBHHHHHHHHBBBB',
        'BBBKKKKKKKKKKBBB',
        'BDDDDDDDDDDDDDDB',
        'BBBDDDDDDDDDDBBB',
        'BBWWWWBBBBWWWWBB',
        'BWWKBWWBBWWKBWWB',
        'BWWWWWWBBWWWWWWB',
        'BWWBBBKKKKBBBWWB',
        'BBWWWWKGGKWWWWBB',
        'BBBBBKKKKKKBBBBB',
        'BBBBBBKKKKBBBBBB',
        '..BBBBBBBBBBBB..'
    )
    $images = New-Object System.Collections.Generic.List[byte[]]
    $sizes = 16, 24, 32, 48, 64, 128, 256
    foreach ($size in $sizes) {
        $bitmap = if ($natives.ContainsKey($size)) { $natives[$size] } else { Enlarge $natives[64] ($size / 64) }
        [byte[]]$bytes = if ($size -ge 128) { Png $bitmap } else { Dib $bitmap }
        $images.Add($bytes)
        if ($size -eq 256) { $bitmap.Save((Join-Path $assets 'keep.png'), [System.Drawing.Imaging.ImageFormat]::Png) }
    }
    if ($PreviewDir) { foreach ($k in $natives.Keys) { (Enlarge $natives[$k] (512 / $k)).Save((Join-Path $PreviewDir "n$k.png")) } }
    $natives[32].Save((Join-Path $pixelDir 'keep_badge.png'), [System.Drawing.Imaging.ImageFormat]::Png)

    $out = New-Object System.IO.MemoryStream
    $writer = New-Object System.IO.BinaryWriter $out
    $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $edgeSize = if ($sizes[$i] -ge 256) { 0 } else { $sizes[$i] }
        $writer.Write([byte]$edgeSize); $writer.Write([byte]$edgeSize); $writer.Write([byte]0); $writer.Write([byte]0)
        $writer.Write([uint16]1); $writer.Write([uint16]32)
        $writer.Write([uint32]$images[$i].Length); $writer.Write([uint32]$offset)
        $offset += $images[$i].Length
    }
    foreach ($image in $images) { $writer.Write([byte[]]$image) }
    $writer.Flush()
    [IO.File]::WriteAllBytes((Join-Path $assets 'keep.ico'), $out.ToArray())

    # Logotipo completo: 128x72 na grade, ampliado 2x na tela de entrada e 4x no README.
    $logoSource = Render 'keep-logo.svg' 1024 576
    $logo = Pixelate $logoSource 128 72
    $logo.Save((Join-Path $pixelDir 'logo.png'), [System.Drawing.Imaging.ImageFormat]::Png)
    (Enlarge $logo 4).Save((Join-Path $design 'keep-logo-pixel.png'), [System.Drawing.Imaging.ImageFormat]::Png)
    # Ícone de transmitir (24x24): um ponto com ondas dos dois lados, o sinal universal de "no ar".
    $live = New-Object System.Drawing.Bitmap 24, 24, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    for ($y = 0; $y -lt 24; $y++) {
        for ($x = 0; $x -lt 24; $x++) {
            $dx = $x - 11.5; $dy = $y - 11.5
            $d = [Math]::Sqrt($dx * $dx + $dy * $dy)
            $side = [Math]::Abs($dy) -le [Math]::Abs($dx) * 1.05
            $on = ($d -le 3.4) -or ($side -and (($d -ge 6.1 -and $d -le 7.7) -or ($d -ge 9.5 -and $d -le 11.1)))
            if ($on) { $live.SetPixel($x, $y, [System.Drawing.Color]::White) }
        }
    }
    $live.Save((Join-Path $pixelDir 'icon_broadcast.png'), [System.Drawing.Imaging.ImageFormat]::Png)
    if ($PreviewDir) { (Enlarge $live 16).Save((Join-Path $PreviewDir 'live.png')) }
    Write-Host "Arquivos gravados em $assets"
} finally {
    Start-Sleep -Milliseconds 500
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
