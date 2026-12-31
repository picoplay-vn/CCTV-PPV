$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$source = [System.Drawing.Image]::FromFile((Resolve-Path 'assets/icon.png'))
try {
    $size = 256
    $bitmap = New-Object System.Drawing.Bitmap($size, $size)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.DrawImage($source, 0, 0, $size, $size)
    } finally { $graphics.Dispose() }
    $png = New-Object System.IO.MemoryStream
    try {
        $bitmap.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
        $bytes = $png.ToArray()
        $file = [System.IO.File]::Create((Join-Path (Get-Location) 'assets/icon.ico'))
        try {
            $writer = New-Object System.IO.BinaryWriter($file)
            $writer.Write([uint16]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]1)
            $writer.Write([byte]0)
            $writer.Write([byte]0)
            $writer.Write([byte]0)
            $writer.Write([byte]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]$bytes.Length)
            $writer.Write([uint32]22)
            $writer.Write($bytes)
        } finally { $file.Dispose() }
    } finally { $png.Dispose(); $bitmap.Dispose() }
} finally { $source.Dispose() }
