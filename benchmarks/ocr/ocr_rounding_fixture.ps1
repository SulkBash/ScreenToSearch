param([string]$OutputDir = 'rust/target/rounding-bench/inputs')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$cases = @(
    @{ Name='desktop_1366'; Width=1366; Height=768; Dark=$false },
    @{ Name='desktop_1920'; Width=1920; Height=1080; Dark=$true },
    @{ Name='desktop_2048'; Width=2048; Height=1152; Dark=$false },
    @{ Name='desktop_1280'; Width=1280; Height=720; Dark=$true }
)
$labels = @('Inbox','Messages','Notifications','Downloads','Tasks','Calendar','Projects','Favorites','Updates','Reminders')
$extras = @('Search settings','Recent activity','Account preferences','Open documents','Privacy and security','Help and support')
$encoding = [System.Text.UTF8Encoding]::new($false)
foreach ($case in $cases) {
    $bitmap = [System.Drawing.Bitmap]::new($case.Width, $case.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $background = if ($case.Dark) { [System.Drawing.Color]::FromArgb(30,33,39) } else { [System.Drawing.Color]::FromArgb(248,249,251) }
    $foreground = if ($case.Dark) { [System.Drawing.Color]::FromArgb(240,242,245) } else { [System.Drawing.Color]::FromArgb(35,39,45) }
    $graphics.Clear($background)
    $brush = [System.Drawing.SolidBrush]::new($foreground)
    $format = [System.Drawing.StringFormat]::GenericTypographic.Clone()
    $format.FormatFlags = $format.FormatFlags -bor [System.Drawing.StringFormatFlags]::MeasureTrailingSpaces
    $lines = [System.Collections.Generic.List[string]]::new()
    function Draw-Line([string]$text, [int]$x, [int]$y, [int]$size) {
        $font = [System.Drawing.Font]::new('Segoe UI', $size, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
        try {
            $graphics.DrawString($text, $font, $brush, [single]$x, [single]$y, $format)
            $measured = $graphics.MeasureString($text, $font, [System.Drawing.PointF]::new($x,$y), $format)
            $w = [int][Math]::Ceiling($measured.Width) + 6
            $h = [int][Math]::Ceiling($measured.Height) + 6
            $lines.Add("$($x-3)`t$($y-3)`t$w`t$h`t$text")
        } finally { $font.Dispose() }
    }
    for ($i=0; $i -lt 10; $i++) {
        $x = 45 + ($i % 5) * 235
        $y = 50 + [Math]::Floor($i / 5) * 210
        Draw-Line $labels[$i] $x $y (16 + ($i % 8))
        Draw-Line ([string]$i) $x ($y + 39) 14
    }
    for ($i=0; $i -lt $extras.Count; $i++) {
        $x = 45 + ($i % 3) * 380
        $y = 500 + [Math]::Floor($i / 3) * 65
        Draw-Line $extras[$i] $x $y (15 + ($i % 6))
    }
    $bitmap.Save((Join-Path (Resolve-Path $OutputDir) ($case.Name + '.png')), [System.Drawing.Imaging.ImageFormat]::Png)
    [System.IO.File]::WriteAllLines((Join-Path (Resolve-Path $OutputDir) ($case.Name + '.tsv')), $lines, $encoding)
    $format.Dispose(); $brush.Dispose(); $graphics.Dispose(); $bitmap.Dispose()
    Write-Output "$($case.Name): $($case.Width)x$($case.Height), $($lines.Count) lines"
}
