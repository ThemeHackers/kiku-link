<#
.SYNOPSIS
    Replaces the KikuLink app icon everywhere from one source image.

.DESCRIPTION
    One-command rebrand for the icon: the source image (png/jpg, any size)
    is center-cropped to a square and becomes app/resources/icon-source.png
    (the old artwork is replaced). From it this script generates
    app/resources/app.ico (every program embeds it: kikulink.exe,
    kikulink-core.exe, kikulink-driver.exe, kikulink-island.exe) and
    app/src/ui/resources/app-icon.png (About screen, setup wizard).

    The website does not carry the icon locally any more: the KikuLink
    page loads it from the public Supabase Storage bucket kikulink-icon
    (kikulink-icon.png at 256px, apple-touch-icon.png at 180px). When a
    secret key for that project is available (env SUPABASE_SECRET_KEY or
    -SupabaseSecretKey; treat it like any service credential - rotate it
    after sharing it), this script uploads both objects (upsert) and
    verifies the public URLs answer. Without a key it only prints the
    upload step. The app itself never reads the bucket: its icon comes
    from app.ico through each program's build.rs.

    The 16/20px entries are redrawn simplifications (purple tile,
    crystal, arc band, wave bars - see app/resources/make_icon.py, whose
    logic this mirrors in PowerShell so no Python/Pillow is needed);
    24px and up are downscales of the source.

    After running, rebuild so the programs pick the new icon up
    (build.rs files rerun on app.ico changes):
        cargo build --release -p kikulink-ui -p kikulink-island -p kikulink-core-exe -p kikulink-driver
    For the installed copy (Start menu/desktop shortcut icons, the
    service folder), rebuild and reinstall the installer package
    (pwsh ./build.ps1 -Release) - installed exes and shortcuts refresh
    then. -RefreshCache only refreshes this machine's icon cache.

.PARAMETER Source
    Path to the new artwork (png or jpg). Center-cropped to a square.

.PARAMETER SupabaseUrl
    Project URL of the KikuLink Supabase project (default: the releases
    project the website downloads already use).

.PARAMETER SupabaseBucket
    Public bucket holding the website icons (default: kikulink-icon).

.PARAMETER SupabaseSecretKey
    Secret key for uploads to that bucket. Prefer the SUPABASE_SECRET_KEY
    environment variable over typing it here.

.PARAMETER RefreshCache
    Clear the Windows icon cache and restart Explorer afterwards, so
    desktop/shortcut/taskbar icons refresh at once instead of showing
    the cached previous icon.

.EXAMPLE
    pwsh tools/update-icon.ps1 -Source C:\path\new-artwork.png
    pwsh tools/update-icon.ps1 -Source C:\path\new-artwork.png -RefreshCache
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Source,
    [string]$SupabaseUrl = 'https://nkmtfozqyohlzzrqjzwt.supabase.co',
    [string]$SupabaseBucket = 'kikulink-icon',
    [string]$SupabaseSecretKey = $env:SUPABASE_SECRET_KEY,
    [switch]$RefreshCache
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$repo = Split-Path $PSScriptRoot -Parent

if (-not (Test-Path -LiteralPath $Source)) { throw "source image not found: $Source" }
$artwork = [System.Drawing.Image]::FromFile($Source)
$side = [Math]::Min($artwork.Width, $artwork.Height)
$square = New-Object System.Drawing.Bitmap $side, $side
$sg = [System.Drawing.Graphics]::FromImage($square)
$sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
$sg.DrawImage($artwork, (-[int](($artwork.Width - $side) / 2)), (-[int](($artwork.Height - $side) / 2)))
$sg.Dispose(); $artwork.Dispose()
$sourcePass = Join-Path $repo 'app\resources\icon-source.png'
$square.Save($sourcePass, [System.Drawing.Imaging.ImageFormat]::Png)
"icon-source.png <- $Source ($side x $side, center-cropped)"

function Col([int]$r, [int]$g, [int]$b, [int]$a = 255) { return [System.Drawing.Color]::FromArgb($a, $r, $g, $b) }
# The current artwork's tile (see make_icon.py; update both together)
$TILE_LEFT = Col 0x2A 0x0A 0x5E
$TILE_RIGHT = Col 0x6D 0x28 0xD9
$RIM_LEFT = Col 0xC4 0xB5 0xFD
$RIM_RIGHT = Col 0xDD 0xD6 0xFE
$CRYSTAL = Col 0x67 0xE8 0xF9
$CRYSTAL_LIGHT = Col 0xA5 0xF3 0xFC
$WHITE = Col 0xF0 0xF9 0xFF

function RoundedRectPath([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

function New-Tile([int]$size) {
    $SS = 8
    $n = $size * $SS
    $rim = [Math]::Max(1.0, $size * 0.04) * $SS
    $bmp = New-Object System.Drawing.Bitmap $n, $n
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $brushRim = New-Object System.Drawing.Drawing2D.LinearGradientBrush([System.Drawing.PointF]::new(0, 0), [System.Drawing.PointF]::new($n, 0), $RIM_LEFT, $RIM_RIGHT)
    $p1 = RoundedRectPath 0 0 $n $n ([single](0.2 * $n))
    $g.FillPath($brushRim, $p1); $p1.Dispose(); $brushRim.Dispose()
    $brushTile = New-Object System.Drawing.Drawing2D.LinearGradientBrush([System.Drawing.PointF]::new(0, 0), [System.Drawing.PointF]::new($n, 0), $TILE_LEFT, $TILE_RIGHT)
    $ir = [single](0.2 * $n - $rim)
    $p2 = RoundedRectPath ([single]$rim) ([single]$rim) ([single]($n - 2 * $rim)) ([single]($n - 2 * $rim)) $ir
    $g.FillPath($brushTile, $p2); $p2.Dispose(); $brushTile.Dispose()
    $g.Dispose()
    return $bmp
}

function Resize-Bmp([System.Drawing.Image]$srcBmp, [int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $gg = [System.Drawing.Graphics]::FromImage($bmp)
    $gg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $gg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $gg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $gg.DrawImage($srcBmp, 0, 0, $size, $size)
    $gg.Dispose()
    return $bmp
}

function Render20 {
    $size = 20; $SS = 8; $n = $size * $SS
    $bmp = New-Tile $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $U = { param($v) [single]($v * $n) }
    $stroke = [single]([Math]::Round([Math]::Max(1.5 / $size, 0.09) * $n))
    $pen = New-Object System.Drawing.Pen $WHITE, $stroke
    $ro = (& $U 0.30) + $stroke / 2
    $cx = & $U 0.5; $cy = & $U 0.52
    $g.DrawArc($pen, ($cx - $ro), ($cy - $ro), (2 * $ro), (2 * $ro), 180, 180)
    $pen.Dispose()
    $crystalPts = @(
        [System.Drawing.PointF]::new((& $U 0.5), (& $U 0.34)),
        [System.Drawing.PointF]::new((& $U 0.68), (& $U 0.52)),
        [System.Drawing.PointF]::new((& $U 0.56), (& $U 0.66)),
        [System.Drawing.PointF]::new((& $U 0.5), (& $U 0.78)),
        [System.Drawing.PointF]::new((& $U 0.44), (& $U 0.66)),
        [System.Drawing.PointF]::new((& $U 0.32), (& $U 0.52))
    )
    $g.FillPolygon([System.Drawing.SolidBrush]::new($CRYSTAL), $crystalPts)
    $facetPts = @(
        [System.Drawing.PointF]::new((& $U 0.5), (& $U 0.34)),
        [System.Drawing.PointF]::new((& $U 0.56), (& $U 0.66)),
        [System.Drawing.PointF]::new((& $U 0.5), (& $U 0.78))
    )
    $g.FillPolygon([System.Drawing.SolidBrush]::new($CRYSTAL_LIGHT), $facetPts)
    $barBrush = [System.Drawing.SolidBrush]::new($WHITE)
    $heights = @(0.05, 0.09, 0.13, 0.09, 0.05)
    for ($i = 0; $i -lt $heights.Count; $i++) {
        $x = 0.30 + $i * 0.10; $h = $heights[$i]
        $bp = RoundedRectPath (& $U ($x - 0.022)) (& $U (0.90 - $h)) (& $U 0.044) (& $U $h) ($stroke / 2)
        $g.FillPath($barBrush, $bp); $bp.Dispose()
    }
    $barBrush.Dispose()
    $g.Dispose()
    $small = Resize-Bmp $bmp $size
    $bmp.Dispose()
    return $small
}

# 16 px: drawn pixel by pixel (C = crystal, W = white arcs/wave bars),
# the same map as make_icon.py
$PIXELS_16 = @(
    '................',
    '..WW......WW....',
    '.W..W....W..W...',
    '.W........W.....',
    '......CCCC......',
    '.....CCCCCC.....',
    '....CCWWCCCC....',
    '....CCCCCCCC....',
    '.....CCCCCC.....',
    '......CCCC......',
    '......CCCC......',
    '.....W..W.......',
    '..W..W..W..W....',
    '..W..W..W..W....',
    '................',
    '................'
)
foreach ($row in $PIXELS_16) { if ($row.Length -ne 16) { throw "pixel row length $($row.Length): $row" } }

function Render16 {
    $tile = New-Tile 16
    $small = Resize-Bmp $tile 16
    $tile.Dispose()
    $map = @{ C = $CRYSTAL; W = $WHITE }
    for ($y = 0; $y -lt 16; $y++) {
        for ($x = 0; $x -lt 16; $x++) {
            $ch = $PIXELS_16[$y][$x].ToString()
            if ($map.ContainsKey($ch)) { $small.SetPixel($x, $y, $map[$ch]) }
        }
    }
    return $small
}

function Bmp-ToBytes([System.Drawing.Image]$bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bytes = $ms.ToArray()
    $ms.Dispose()
    Write-Output $bytes -NoEnumerate
}

$sizes = @(16, 20, 24, 32, 40, 48, 64, 256)
$blobs = @{}
foreach ($s in $sizes) {
    if ($s -eq 16) { $bmp = Render16 }
    elseif ($s -eq 20) { $bmp = Render20 }
    else { $bmp = Resize-Bmp $square $s }
    $blobs[$s] = Bmp-ToBytes $bmp
    $bmp.Dispose()
}
$appleBmp = Resize-Bmp $square 180
$applePath = Join-Path $env:TEMP 'kikulink-apple-touch-icon.png'
$appleBmp.Save($applePath, [System.Drawing.Imaging.ImageFormat]::Png)
$appleBmp.Dispose()
$square.Dispose()

$icoPath = Join-Path $repo 'app\resources\app.ico'
$fs = [System.IO.File]::Open($icoPath, [System.IO.FileMode]::Create)
$bw = New-Object System.IO.BinaryWriter($fs)
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
foreach ($s in $sizes) {
    $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32)
    $bw.Write([uint32]$blobs[$s].Length); $bw.Write([uint32]$offset)
    $offset += $blobs[$s].Length
}
foreach ($s in $sizes) { $bw.Write($blobs[$s]) }
$bw.Flush(); $bw.Dispose(); $fs.Dispose()
[IO.File]::WriteAllBytes((Join-Path $repo 'app\src\ui\resources\app-icon.png'), $blobs[256])
"app.ico + app-icon.png regenerated ($((Get-Item $icoPath).Length) bytes)"

# Read the .ico back: header count and entry sizes must cover the set
$icoBytes = [IO.File]::ReadAllBytes($icoPath)
$entryCount = [BitConverter]::ToUInt16($icoBytes, 4)
$entrySizes = @()
for ($i = 0; $i -lt $entryCount; $i++) {
    $d = [int]$icoBytes[6 + $i * 16]
    $entrySizes += $(if ($d -eq 0) { 256 } else { $d })
}
if ($entryCount -ne $sizes.Count) { throw "app.ico has $entryCount entries, expected $($sizes.Count)" }
"app.ico verified: $entryCount entries ($($entrySizes -join ', '))"

# Website icons live in Supabase Storage now (the page loads them from
# the public bucket); upload both sizes when a secret key is available
$publicRoot = "$SupabaseUrl/storage/v1/object/public/$SupabaseBucket"
if ($SupabaseSecretKey) {
    $uploads = @(
        @{ Name = 'kikulink-icon.png'; Bytes = $blobs[256] },
        @{ Name = 'apple-touch-icon.png'; Path = $applePath }
    )
    foreach ($u in $uploads) {
        $tmpFile = $null
        if ($u.Path) { $tmpFile = $u.Path }
        else {
            $tmpFile = Join-Path $env:TEMP $u.Name
            [IO.File]::WriteAllBytes($tmpFile, $u.Bytes)
        }
        $resp = curl.exe -s -X POST "$SupabaseUrl/storage/v1/object/$SupabaseBucket/$($u.Name)" `
            -H "apikey: $SupabaseSecretKey" -H "Authorization: Bearer $SupabaseSecretKey" `
            -H 'Content-Type: image/png' -H 'x-upsert: true' --data-binary "@$tmpFile"
        if ($LASTEXITCODE -ne 0 -or $resp -notmatch '"Key"') { throw "upload of $($u.Name) failed: $resp" }
        if (-not $u.Path) { Remove-Item $tmpFile -Force -ErrorAction SilentlyContinue }
        "uploaded $($u.Name) -> $publicRoot/$($u.Name)"
    }
    foreach ($n in @('kikulink-icon.png', 'apple-touch-icon.png')) {
        $probe = curl.exe -s -o NUL -w "%{http_code}" "$publicRoot/$n"
        if ($probe -ne '200') { throw "public GET of $n answered $probe after upload" }
    }
    "website icons live at $publicRoot (no website commit needed for an icon-only change)"
    Remove-Item $applePath -Force -ErrorAction SilentlyContinue
} else {
    "no SUPABASE_SECRET_KEY: skipped the bucket upload. The page already points at $publicRoot - upload kikulink-icon.png (256) and apple-touch-icon.png (180) there (or rerun with the env var set)."
}

if ($RefreshCache) {
    Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
    Get-Item "$env:LOCALAPPDATA\IconCache.db", "$env:LOCALAPPDATA\Microsoft\Windows\Explorer\iconcache_*.db" -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
    Start-Process explorer.exe
    Start-Sleep -Seconds 3
    "icon cache cleared, Explorer restarted"
}

"Done. Rebuild so every program embeds the new icon:"
"  cargo build --release -p kikulink-ui -p kikulink-island -p kikulink-core-exe -p kikulink-driver"
"For the installed copy (Start menu/desktop icons): reinstall from a fresh installer build (pwsh ./build.ps1 -Release)."
